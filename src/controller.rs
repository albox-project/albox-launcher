//! Launcher UI controller: wires `MainWindow` callbacks, focus state, and broker updates.

use crate::debug::DebugLog;
use crate::dispatcher::{Command, Operation, Update};
use crate::model::{Direction, Tile};
use crate::navigation::{
    default_focus, grid_slot_focus, home_row_focus, DefaultFocus, FocusSection, GridMove, GridSlot,
    HomeSection, COLUMNS,
};
use crate::{tile_view, MainWindow, TileView};
use slint::{ComponentHandle, Model, SharedString};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const MODE_BROWSE: i32 = 0;
const MODE_LAUNCHING: i32 = 1;
/// Long-press duration on OK/Enter to open the tile context menu.
pub const HOLD_MS: u64 = 500;
/// Duration a toast message stays visible.
pub const TOAST_MS: u64 = 4000;
/// The media card is the only widget; it has no backend yet and is always populated.
const HAS_WIDGET: bool = true;
const MEDIA_ACTIONS: [&str; 3] = ["media_previous", "media_pause", "media_next"];

thread_local! {
    static UI_HANDLES: RefCell<Option<Rc<LauncherHandles>>> = const { RefCell::new(None) };
}

/// Register the active thread-local controller handles for broker event delivery.
pub fn install_ui_handles(handles: Rc<LauncherHandles>) {
    UI_HANDLES.with(|slot| *slot.borrow_mut() = Some(handles));
}

#[must_use]
pub fn view_at(views: &slint::VecModel<TileView>, index: usize) -> Option<TileView> {
    views.row_data(index)
}

pub fn show_toast(window: &MainWindow, timer: &Rc<slint::Timer>, message: &str) {
    window.set_toast(message.into());
    let weak = window.as_weak();
    timer.start(
        slint::TimerMode::SingleShot,
        Duration::from_millis(TOAST_MS),
        move || {
            if let Some(w) = weak.upgrade() {
                w.set_toast("".into());
            }
        },
    );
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

/// Mutable UI state and timers owned by the launcher event loop thread.
pub struct LauncherHandles {
    pub tiles: Rc<RefCell<Vec<Tile>>>,
    pub views: Rc<slint::VecModel<TileView>>,
    pub state: Rc<Cell<usize>>,
    pub home_apps_last_focus: Rc<Cell<usize>>,
    pub grid_last_focus: Rc<Cell<GridSlot>>,
    pub home_section: Rc<Cell<HomeSection>>,
    pub pre_hamburger: Rc<Cell<FocusSection>>,
    pub hold_timer: Rc<slint::Timer>,
    pub held: Rc<Cell<bool>>,
    pub hold_fired: Rc<Cell<bool>>,
    pub toast_timer: Rc<slint::Timer>,
    pub clock_timer: Rc<slint::Timer>,
    pub running: Rc<RefCell<HashSet<String>>>,
    pub available: Rc<Cell<bool>>,
    pub debug: Rc<DebugLog>,
    /// No focus move since the default: a new app list applies the default again.
    pub focus_is_default: Rc<Cell<bool>>,
}

impl LauncherHandles {
    pub fn log_focus(&self, window: &MainWindow) {
        self.debug.log("LAUNCHER_FOCUS", |fields| {
            let state = self.state.get();
            let (section, index) = match window.get_focus_zone() {
                0 => ("hamburger", 0),
                1 => ("widgets", 0),
                2 => (
                    "widget_controls",
                    window.get_widget_control().max(0) as usize,
                ),
                4 => ("quick", state),
                5 => ("grid", state),
                _ => ("apps", state),
            };
            fields.push_str(&format!(" section={section} index={index}"));
            if matches!(section, "grid" | "apps" | "quick") {
                if let Some(tile) = self.tiles.borrow().get(index) {
                    fields.push_str(" id=");
                    fields.push_str(&tile.id);
                }
            }
        });
    }

    pub fn log_drawer(&self, window: &MainWindow) {
        let open = window.get_side_menu_open();
        if self.debug.drawer_open.replace(open) == open {
            return;
        }
        self.debug.log("LAUNCHER_DRAWER", |fields| {
            fields.push_str(if open { " open=1" } else { " open=0" });
        });
        self.debug.log("LAUNCHER_ANIM", |fields| {
            fields.push_str(if open {
                " intent=drawer_open"
            } else {
                " intent=drawer_close"
            });
        });
    }

    fn log_menu_open(&self) {
        self.debug.log("LAUNCHER_ACTION", |fields| {
            fields.push_str(" op=menu_open");
            if let Some(tile) = self.tiles.borrow().get(self.state.get()) {
                fields.push_str(" id=");
                fields.push_str(&tile.id);
            }
        });
    }

    fn focus_key(&self, window: &MainWindow) -> (i32, usize, i32) {
        (
            window.get_focus_zone(),
            self.state.get(),
            window.get_widget_control(),
        )
    }

    pub fn cancel_hold(&self, window: &MainWindow) {
        self.held.set(false);
        self.hold_fired.set(false);
        self.hold_timer.stop();
        window.set_pressed(false);
    }

    pub fn restore_home_focus(&self, window: &MainWindow) {
        let count = self.tiles.borrow().len();
        if count == 0 && self.home_section.get() == HomeSection::Apps {
            self.focus_default(window);
            return;
        }
        let home_idx = self
            .home_apps_last_focus
            .get()
            .min(count.min(COLUMNS).saturating_sub(1));
        self.state.set(home_idx);
        window.set_focused_index(home_idx as i32);
        window.set_widget_control(-1);
        window.set_widgets_focused(self.home_section.get() == HomeSection::Widgets);
    }

    /// Put focus on the default place. Home only: callers leave the grid first.
    pub fn focus_default(&self, window: &MainWindow) {
        self.focus_is_default.set(true);
        self.home_apps_last_focus.set(0);
        self.state.set(0);
        window.set_focused_index(0);
        window.set_widget_control(-1);
        window.set_quick_focused(false);
        match default_focus(self.tiles.borrow().len(), HAS_WIDGET) {
            DefaultFocus::FirstApp => {
                self.home_section.set(HomeSection::Apps);
                window.set_hamburger_focused(false);
                window.set_widgets_focused(false);
            }
            DefaultFocus::Widget => {
                self.home_section.set(HomeSection::Widgets);
                window.set_hamburger_focused(false);
                window.set_widgets_focused(true);
            }
            DefaultFocus::MenuButton => self.focus_menu_button(window, FocusSection::HomeApps),
        }
    }

    /// Leave the widget row for the remembered app; without apps nothing moves.
    fn focus_app_row(&self, window: &MainWindow) {
        let count = self.tiles.borrow().len();
        if count == 0 {
            return;
        }
        self.home_section.set(HomeSection::Apps);
        let next = self.home_apps_last_focus.get().min(count.min(COLUMNS) - 1);
        self.state.set(next);
        window.set_focused_index(next as i32);
        window.set_widgets_focused(false);
    }

    /// Focus a grid slot: the app index, the section and the scroll position.
    fn set_grid_slot(&self, window: &MainWindow, slot: GridSlot) {
        let index = slot.app();
        self.grid_last_focus.set(slot);
        self.state.set(index);
        window.set_quick_focused(matches!(slot, GridSlot::Quick(_)));
        window.set_focused_index(index as i32);
        self.sync_grid_scroll(window, index, self.tiles.borrow().len());
    }

    /// The remembered grid slot, clamped to the current catalogue.
    fn last_grid_slot(&self) -> GridSlot {
        let count = self.tiles.borrow().len();
        match self.grid_last_focus.get() {
            GridSlot::Quick(k) => GridSlot::Quick(k.min(count.min(COLUMNS).saturating_sub(1))),
            GridSlot::All(i) => GridSlot::All(i.min(count.saturating_sub(1))),
        }
    }

    /// Move focus to the menu button, remembering where it came from.
    fn focus_menu_button(&self, window: &MainWindow, from: FocusSection) {
        self.pre_hamburger.set(from);
        window.set_hamburger_focused(true);
        window.set_widgets_focused(false);
        window.set_widget_control(-1);
    }

    /// A pointer put focus on a tile.
    fn focus_tile(&self, window: &MainWindow, index: usize, quick: bool) {
        self.focus_is_default.set(false);
        window.set_hamburger_focused(false);
        window.set_widgets_focused(false);
        window.set_widget_control(-1);
        if window.get_grid_view() {
            let slot = if quick {
                GridSlot::Quick(index)
            } else {
                GridSlot::All(index)
            };
            self.set_grid_slot(window, slot);
        } else {
            self.home_section.set(HomeSection::Apps);
            self.home_apps_last_focus.set(index);
            self.state.set(index);
            window.set_focused_index(index as i32);
        }
    }

    pub fn sync_grid_scroll(&self, window: &MainWindow, index: usize, count: usize) {
        let visible = window.get_grid_visible_rows().max(1) as usize;
        let total_rows = count.div_ceil(COLUMNS);
        let max_scroll = total_rows.saturating_sub(visible);
        let row = if count == 0 {
            0
        } else {
            index.min(count - 1) / COLUMNS
        };
        let mut scroll = (window.get_grid_scroll_row().max(0) as usize).min(max_scroll);
        if row < scroll {
            scroll = row;
        } else if row >= scroll + visible {
            scroll = row + 1 - visible;
        }
        window.set_grid_scroll_row(scroll as i32);
    }

    pub fn enter_grid(&self, window: &MainWindow) {
        let was_grid = window.get_grid_view();
        let count = self.tiles.borrow().len();
        self.focus_is_default.set(false);
        if !was_grid {
            // The home section is kept up to date by every move.
            self.home_apps_last_focus.set(self.state.get());
        }
        window.set_hamburger_focused(false);
        window.set_widgets_focused(false);
        window.set_widget_control(-1);
        // Focus before grid_view, so no other tile starts to grow in between.
        self.set_grid_slot(window, self.last_grid_slot());
        window.set_grid_view(true);
        if count == 0 {
            self.focus_menu_button(window, FocusSection::Grid);
        }
        if !was_grid {
            self.debug
                .log("LAUNCHER_VIEW", |fields| fields.push_str(" view=grid"));
            self.debug.log("LAUNCHER_ANIM", |fields| {
                fields.push_str(" intent=grid_open")
            });
        }
    }

    /// Set the grid off, if it is on, and say whether it was.
    fn leave_grid(&self, window: &MainWindow) -> bool {
        let was_grid = window.get_grid_view();
        if was_grid {
            window.set_grid_view(false);
            self.debug
                .log("LAUNCHER_VIEW", |fields| fields.push_str(" view=home"));
            self.debug.log("LAUNCHER_ANIM", |fields| {
                fields.push_str(" intent=grid_close")
            });
        }
        was_grid
    }

    /// Back from the grid: Home with its remembered focus.
    pub fn exit_grid_to_home(&self, window: &MainWindow) {
        self.leave_grid(window);
        self.restore_home_focus(window);
    }

    pub fn apply(&self, window: &MainWindow, update: Update) {
        match update {
            Update::Snapshot { tiles, running } => {
                let home_id = self
                    .tiles
                    .borrow()
                    .get(self.home_apps_last_focus.get())
                    .map(|t| t.id.clone());
                let grid_slot = self.grid_last_focus.get();
                let grid_id = self
                    .tiles
                    .borrow()
                    .get(grid_slot.app())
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
                let count = self.tiles.borrow().len();
                let max_idx = count.saturating_sub(1);
                let quick = count.min(COLUMNS);
                let next_home = home_id
                    .and_then(|id| self.tiles.borrow().iter().position(|tile| tile.id == id))
                    .filter(|&i| i < quick)
                    .unwrap_or_else(|| {
                        self.home_apps_last_focus.get().min(quick.saturating_sub(1))
                    });
                let found = grid_id
                    .and_then(|id| self.tiles.borrow().iter().position(|tile| tile.id == id));
                let next_grid = match (grid_slot, found) {
                    (GridSlot::Quick(_), Some(i)) if i < quick => GridSlot::Quick(i),
                    (_, Some(i)) => GridSlot::All(i),
                    (GridSlot::Quick(k), None) => GridSlot::Quick(k.min(quick.saturating_sub(1))),
                    (GridSlot::All(i), None) => GridSlot::All(i.min(max_idx)),
                };
                self.home_apps_last_focus.set(next_home);
                self.grid_last_focus.set(next_grid);
                self.cancel_hold(window);
                window.set_mode(MODE_BROWSE);
                window.set_menu_items(menu_model(&[]));
                window.set_side_menu_open(false);
                window.set_hamburger_focused(false);
                window.set_widget_control(-1);
                if window.get_grid_view() {
                    self.set_grid_slot(window, next_grid);
                    if count == 0 {
                        self.focus_menu_button(window, FocusSection::Grid);
                    }
                } else if self.focus_is_default.get()
                    || (count == 0 && self.home_section.get() == HomeSection::Apps)
                {
                    self.focus_default(window);
                    self.sync_grid_scroll(window, next_grid.app(), count);
                } else {
                    self.state.set(next_home);
                    window.set_focused_index(next_home as i32);
                    window.set_widgets_focused(self.home_section.get() == HomeSection::Widgets);
                    self.sync_grid_scroll(window, next_grid.app(), count);
                }
                self.log_drawer(window);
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
    debug: &DebugLog,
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
    debug.log("LAUNCHER_ACTION", |fields| {
        fields.push_str(&format!(" op={} id={id}", format!("{op:?}").to_lowercase()));
    });
    if op == Operation::Launch {
        window.set_mode(MODE_LAUNCHING);
    }
}

/// Bind all `MainWindow` callbacks, timers, and focus logic to the broker command channel.
#[must_use]
pub fn wire_window(window: &MainWindow, sender: SyncSender<Command>) -> Rc<LauncherHandles> {
    let handles = Rc::new(LauncherHandles {
        tiles: Rc::new(RefCell::new(Vec::new())),
        views: Rc::new(slint::VecModel::default()),
        state: Rc::new(Cell::new(0)),
        home_apps_last_focus: Rc::new(Cell::new(0)),
        grid_last_focus: Rc::new(Cell::new(GridSlot::Quick(0))),
        home_section: Rc::new(Cell::new(HomeSection::Apps)),
        pre_hamburger: Rc::new(Cell::new(FocusSection::HomeApps)),
        hold_timer: Rc::new(slint::Timer::default()),
        held: Rc::new(Cell::new(false)),
        hold_fired: Rc::new(Cell::new(false)),
        toast_timer: Rc::new(slint::Timer::default()),
        clock_timer: Rc::new(slint::Timer::default()),
        running: Rc::new(RefCell::new(HashSet::new())),
        available: Rc::new(Cell::new(false)),
        debug: Rc::new(DebugLog::new()),
        focus_is_default: Rc::new(Cell::new(true)),
    });
    window.set_tiles(handles.views.clone().into());
    window.set_clock_text(local_time_text().into());
    window.set_date_text(local_date_text().into());

    let clock_weak = window.as_weak();
    handles.clock_timer.start(
        slint::TimerMode::Repeated,
        Duration::from_secs(30),
        move || {
            if let Some(w) = clock_weak.upgrade() {
                w.set_clock_text(local_time_text().into());
                w.set_date_text(local_date_text().into());
            }
        },
    );

    wire_focus(window, &handles);
    let activate = wire_actions(window, &handles, sender.clone());
    wire_pointer_and_menus(window, &handles, activate, sender);
    handles
}

fn wire_focus(window: &MainWindow, handles: &Rc<LauncherHandles>) {
    let h = handles.clone();
    let weak = window.as_weak();
    let before_after = h.clone();
    let focus_weak = window.as_weak();
    let move_focus = move |direction: i32| {
        let Some(w) = weak.upgrade() else {
            return;
        };
        let direction = match direction {
            0 => Direction::Left,
            1 => Direction::Right,
            2 => Direction::Up,
            _ => Direction::Down,
        };
        h.cancel_hold(&w);
        let count = h.tiles.borrow().len();

        if w.get_hamburger_focused() {
            if direction == Direction::Down
                && h.pre_hamburger.get() == FocusSection::Grid
                && count == 0
            {
                return;
            }
            if direction == Direction::Down {
                w.set_hamburger_focused(false);
                match h.pre_hamburger.get() {
                    FocusSection::Grid => {
                        h.set_grid_slot(&w, h.last_grid_slot());
                        w.set_grid_view(true);
                    }
                    FocusSection::HomeWidgets => {
                        h.home_section.set(HomeSection::Widgets);
                        h.restore_home_focus(&w);
                    }
                    FocusSection::HomeApps => {
                        h.home_section.set(if count == 0 {
                            HomeSection::Widgets
                        } else {
                            HomeSection::Apps
                        });
                        h.restore_home_focus(&w);
                    }
                }
            }
            return;
        }

        if w.get_grid_view() {
            match grid_slot_focus(h.last_grid_slot(), count, direction) {
                GridMove::MenuButton => h.focus_menu_button(&w, FocusSection::Grid),
                GridMove::Slot(slot) => {
                    h.set_grid_slot(&w, slot);
                    if smoke_mode() {
                        if let Some(tile) = h.tiles.borrow().get(slot.app()) {
                            println!("LAUNCHER_TILE_SELECTED id={}", tile.id);
                        }
                    }
                }
            }
            return;
        }

        if w.get_widgets_focused() {
            let control = w.get_widget_control();
            if control >= 0 {
                match direction {
                    Direction::Left => w.set_widget_control((control - 1).max(0)),
                    Direction::Right => w.set_widget_control((control + 1).min(2)),
                    Direction::Up | Direction::Down => {}
                }
                return;
            }
            match direction {
                // Only the media widget is populated; the empty slots are skipped.
                Direction::Left | Direction::Right => {}
                Direction::Up => h.focus_menu_button(&w, FocusSection::HomeWidgets),
                Direction::Down => {
                    h.focus_app_row(&w);
                }
            }
            return;
        }

        match direction {
            Direction::Up => {
                h.home_section.set(HomeSection::Widgets);
                w.set_widgets_focused(true);
            }
            // Home apps row Down is a no-op per T996; Grid opens via Menu -> Apps.
            Direction::Down => {}
            Direction::Left | Direction::Right => {
                let next = home_row_focus(h.state.get(), count, direction);
                h.state.set(next);
                h.home_apps_last_focus.set(next);
                w.set_focused_index(next as i32);
                if smoke_mode() {
                    if let Some(tile) = h.tiles.borrow().get(next) {
                        println!("LAUNCHER_TILE_SELECTED id={}", tile.id);
                    }
                }
            }
        }
    };
    window.on_move_focus(move |direction| {
        let Some(w) = focus_weak.upgrade() else {
            return;
        };
        let before = before_after.focus_key(&w);
        move_focus(direction);
        if before_after.focus_key(&w) != before {
            before_after.focus_is_default.set(false);
            before_after.log_focus(&w);
        }
    });
}

fn wire_actions(
    window: &MainWindow,
    handles: &Rc<LauncherHandles>,
    sender: SyncSender<Command>,
) -> Rc<dyn Fn(usize)> {
    let activate: Rc<dyn Fn(usize)> = {
        let h = handles.clone();
        let weak = window.as_weak();
        Rc::new(move |index: usize| {
            let Some(w) = weak.upgrade() else {
                return;
            };
            if w.get_side_menu_open() || w.get_menu_items().row_count() > 0 {
                return;
            }
            if !h.available.get() {
                show_toast(&w, &h.toast_timer, "Dispatcher unavailable");
                return;
            }
            if let Some(tile) = h.tiles.borrow().get(index) {
                queue(
                    &sender,
                    &w,
                    &h.toast_timer,
                    &h.debug,
                    Operation::Launch,
                    &tile.id,
                );
            }
        })
    };

    {
        let h = handles.clone();
        let weak = window.as_weak();
        window.on_widget_ok(move || {
            let Some(w) = weak.upgrade() else {
                return;
            };
            match usize::try_from(w.get_widget_control()) {
                Ok(control) => {
                    // Placeholder buttons: there is no media IPC yet.
                    if let Some(op) = MEDIA_ACTIONS.get(control) {
                        h.debug.log("LAUNCHER_ACTION", |fields| {
                            fields.push_str(" op=");
                            fields.push_str(op);
                        });
                    }
                }
                Err(_) => {
                    h.focus_is_default.set(false);
                    w.set_widget_control(1);
                    h.log_focus(&w);
                }
            }
        });
    }
    {
        let a = activate.clone();
        let h = handles.clone();
        window.on_activate(move || a(h.state.get()));
    }
    {
        let held = handles.held.clone();
        let fired = handles.hold_fired.clone();
        let h = handles.clone();
        let weak = window.as_weak();
        window.on_ok_pressed(move || {
            held.set(true);
            fired.set(false);
            start_hold_timer(&h, weak.clone());
            if let Some(w) = weak.upgrade() {
                w.set_pressed(true);
            }
        });
    }
    {
        let held = handles.held.clone();
        let fired = handles.hold_fired.clone();
        let h = handles.clone();
        let a = activate.clone();
        window.on_ok_released(move || {
            let was_held = held.replace(false);
            let was_fired = fired.replace(false);
            if was_held && !was_fired {
                a(h.state.get());
            }
        });
    }
    {
        let h = handles.clone();
        let weak = window.as_weak();
        window.on_ok_canceled(move || {
            if let Some(w) = weak.upgrade() {
                h.cancel_hold(&w);
            }
        });
    }

    activate
}

/// Opens the tile context menu when OK stays down for `HOLD_MS`.
fn start_hold_timer(handles: &Rc<LauncherHandles>, weak: slint::Weak<MainWindow>) {
    // Weak: the timer is owned by the handles.
    let h = Rc::downgrade(handles);
    handles.hold_timer.start(
        slint::TimerMode::SingleShot,
        Duration::from_millis(HOLD_MS),
        move || {
            let (Some(h), Some(w)) = (h.upgrade(), weak.upgrade()) else {
                return;
            };
            if !h.held.get() {
                return;
            }
            h.hold_fired.set(true);
            if !h.tiles.borrow().is_empty() {
                w.set_menu_items(menu_model(&["Start", "Activate", "Stop", "Status"]));
                w.set_menu_selected(0);
                h.log_menu_open();
            }
        },
    );
}

fn wire_pointer_and_menus(
    window: &MainWindow,
    handles: &Rc<LauncherHandles>,
    activate: Rc<dyn Fn(usize)>,
    sender: SyncSender<Command>,
) {
    for quick in [false, true] {
        let h = handles.clone();
        let weak = window.as_weak();
        let hovered = move |index: i32| {
            if let Some(w) = weak.upgrade() {
                if w.get_side_menu_open() || w.get_menu_items().row_count() > 0 {
                    return;
                }
                h.cancel_hold(&w);
                h.focus_tile(&w, index.max(0) as usize, quick);
                h.log_focus(&w);
            }
        };
        if quick {
            window.on_quick_hovered(hovered);
        } else {
            window.on_tile_hovered(hovered);
        }
    }
    {
        let h = handles.clone();
        let h_window = window.as_weak();
        window.on_tile_clicked(move |index| {
            let index = index.max(0) as usize;
            let Some(w) = h_window.upgrade() else {
                return;
            };
            if w.get_side_menu_open() || w.get_menu_items().row_count() > 0 {
                return;
            }
            // Slint set quick-focused to the section of the clicked tile.
            h.focus_tile(&w, index, w.get_quick_focused());
            activate(index);
        });
    }
    {
        let h = handles.clone();
        let weak = window.as_weak();
        window.on_tile_scrolled(move |delta| {
            if let Some(w) = weak.upgrade() {
                // The wheel scrolls the grid only.
                if !w.get_grid_view()
                    || w.get_side_menu_open()
                    || w.get_menu_items().row_count() > 0
                {
                    return;
                }
                h.cancel_hold(&w);
                w.set_hamburger_focused(false);
                w.set_widgets_focused(false);
                let direction = if delta > 0.0 {
                    Direction::Down
                } else {
                    Direction::Up
                };
                let count = h.tiles.borrow().len();
                w.set_widget_control(-1);
                // The wheel never leaves the tiles for the menu button.
                if let GridMove::Slot(slot) = grid_slot_focus(h.last_grid_slot(), count, direction)
                {
                    h.set_grid_slot(&w, slot);
                }
                h.log_focus(&w);
            }
        });
    }
    for quick in [false, true] {
        let h = handles.clone();
        let weak = window.as_weak();
        let context_menu = move |index: i32| {
            if let Some(w) = weak.upgrade() {
                if w.get_side_menu_open() {
                    return;
                }
                h.cancel_hold(&w);
                h.focus_tile(&w, index.max(0) as usize, quick);
                w.set_menu_items(menu_model(&["Start", "Activate", "Stop", "Status"]));
                w.set_menu_selected(0);
                h.log_focus(&w);
                h.log_menu_open();
            }
        };
        if quick {
            window.on_quick_context_menu(context_menu);
        } else {
            window.on_tile_context_menu(context_menu);
        }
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
                h.debug.log("LAUNCHER_ACTION", |fields| {
                    fields.push_str(&format!(" op=status id={}", tile.id));
                });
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
            queue(&sender, &w, &h.toast_timer, &h.debug, op, &tile.id);
        });
    }
    {
        let h = handles.clone();
        let weak = window.as_weak();
        window.on_go_back(move || {
            if let Some(w) = weak.upgrade() {
                h.cancel_hold(&w);
                w.set_mode(MODE_BROWSE);
                if w.get_side_menu_open() {
                    w.set_side_menu_open(false);
                } else if w.get_menu_items().row_count() > 0 {
                    w.set_menu_items(menu_model(&[]));
                } else if w.get_widget_control() >= 0 {
                    w.set_widget_control(-1);
                    h.log_focus(&w);
                } else if !w.get_grid_view()
                    && w.get_widgets_focused()
                    && !h.tiles.borrow().is_empty()
                {
                    // Back on the widget card returns to the app row, as Down does.
                    h.focus_app_row(&w);
                    h.focus_is_default.set(false);
                    h.log_focus(&w);
                } else if w.get_grid_view() {
                    w.set_hamburger_focused(false);
                    h.exit_grid_to_home(&w);
                    h.log_focus(&w);
                }
                h.log_drawer(&w);
            }
        });
    }
    {
        let h = handles.clone();
        let weak = window.as_weak();
        window.on_go_home(move || {
            if let Some(w) = weak.upgrade() {
                h.cancel_hold(&w);
                w.set_mode(MODE_BROWSE);
                w.set_side_menu_open(false);
                w.set_menu_items(menu_model(&[]));
                h.leave_grid(&w);
                h.focus_default(&w);
                h.log_focus(&w);
                h.log_drawer(&w);
            }
        });
    }
    {
        let h = handles.clone();
        let weak = window.as_weak();
        window.on_key_debug(move |_kind| {
            if let Some(w) = weak.upgrade() {
                h.log_drawer(&w);
            }
        });
    }
    {
        let h = handles.clone();
        let weak = window.as_weak();
        window.on_side_menu_clicked(move |index| {
            if let Some(w) = weak.upgrade() {
                h.cancel_hold(&w);
                w.set_side_menu_open(false);
                match index {
                    0 => {
                        h.leave_grid(&w);
                        h.focus_default(&w);
                        h.log_focus(&w);
                    }
                    1 => {
                        h.enter_grid(&w);
                        h.log_focus(&w);
                    }
                    2 => show_toast(&w, &h.toast_timer, "Widgets are not available yet"),
                    3 => show_toast(&w, &h.toast_timer, "Settings are not available yet"),
                    _ => {}
                }
                h.log_drawer(&w);
            }
        });
    }
}

/// Runs on the broker worker; the UI event loop cannot block on this send.
pub fn enqueue_update(updates: &SyncSender<Update>, update: Update) -> bool {
    updates.send(update).is_ok()
}

/// Backpressure is confined to the broker worker: never discard a snapshot or reply.
/// The Slint callback only drains a bounded channel and never waits for the worker.
pub fn deliver_update(
    updates: &SyncSender<Update>,
    receiver: &Arc<Mutex<Receiver<Update>>>,
    scheduled: &Arc<AtomicBool>,
    weak: &slint::Weak<MainWindow>,
    update: Update,
) {
    if !enqueue_update(updates, update) {
        return;
    }
    if scheduled.swap(true, std::sync::atomic::Ordering::AcqRel) {
        return;
    }
    let weak = weak.clone();
    let receiver = receiver.clone();
    let scheduled = scheduled.clone();
    let _ = slint::invoke_from_event_loop(move || {
        scheduled.store(false, std::sync::atomic::Ordering::Release);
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
    });
}

/// Formats the local wall-clock time as `HH:MM` (24-hour).
#[must_use]
pub fn local_time_text() -> String {
    let now = unsafe { libc::time(std::ptr::null_mut()) };
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: `now` and `tm` are valid stack pointers for `localtime_r`.
    let ok = unsafe { libc::localtime_r(&now, &mut tm) };
    if ok.is_null() {
        return "12:00".into();
    }
    format!("{}:{:02}", tm.tm_hour, tm.tm_min)
}

/// Formats `tm` date values (`wday` 0 = Sunday, `mon` 0 = January) as
/// `Sat 26 Dec`; values out of range give that fallback text.
#[must_use]
pub fn format_date_text(wday: i32, mday: i32, mon: i32) -> String {
    const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let day = usize::try_from(wday).ok().and_then(|i| DAYS.get(i));
    let month = usize::try_from(mon).ok().and_then(|i| MONTHS.get(i));
    match (day, month) {
        (Some(day), Some(month)) if (1..=31).contains(&mday) => format!("{day} {mday} {month}"),
        _ => "Sat 26 Dec".into(),
    }
}

/// Formats the local date as `Sat 26 Dec`.
#[must_use]
pub fn local_date_text() -> String {
    let now = unsafe { libc::time(std::ptr::null_mut()) };
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: `now` and `tm` are valid stack pointers for `localtime_r`.
    let ok = unsafe { libc::localtime_r(&now, &mut tm) };
    if ok.is_null() {
        return format_date_text(-1, 0, -1);
    }
    format_date_text(tm.tm_wday, tm.tm_mday, tm.tm_mon)
}
