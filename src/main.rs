use albox_launcher::dispatcher::{self, Command, Operation, Update};
use albox_launcher::model::{home_down_target, Direction, Tile};
use albox_launcher::{tile_view, MainWindow, TileView};
use slint::{ComponentHandle, Model, SharedString};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

thread_local! { static UI_HANDLES: RefCell<Option<Rc<LauncherHandles>>> = const { RefCell::new(None) }; }

const MODE_BROWSE: i32 = 0;
const MODE_LAUNCHING: i32 = 1;
pub const HOLD_MS: u64 = 500;
pub const TOAST_MS: u64 = 4000;
pub const IDLE_MS: u64 = 450;

/// Test seam: when installed, debug lines go to `lines` (without the `t_ms`
/// field) while `enabled` is true, instead of the albox-ipc debug sink.
pub struct DebugSink {
    pub enabled: Rc<Cell<bool>>,
    pub lines: Rc<RefCell<Vec<String>>>,
}

thread_local! { static DEBUG_SINK: RefCell<Option<DebugSink>> = const { RefCell::new(None) }; }

pub fn set_debug_sink(sink: Option<DebugSink>) {
    DEBUG_SINK.with(|slot| *slot.borrow_mut() = sink);
}

/// Writes one debug line to launcher.log and reports whether it was written.
/// `build` appends the ` key=value` fields and runs only when the line is
/// written; it must not call back into the debug sink.
fn debug_emit(tag: &str, build: impl FnOnce(&mut String)) -> bool {
    let test = DEBUG_SINK.with(|slot| {
        slot.borrow()
            .as_ref()
            .map(|sink| (sink.enabled.get(), sink.lines.clone()))
    });
    if let Some((enabled, lines)) = test {
        if !enabled {
            return false;
        }
        let mut line = String::from(tag);
        build(&mut line);
        lines.borrow_mut().push(line);
        return true;
    }
    let wrote = Cell::new(false);
    albox_ipc::debuglog::debug_line("launcher", tag, |fields| {
        wrote.set(true);
        build(fields);
    });
    wrote.get()
}

/// How often the cached debug flag may be re-read from the sink.
pub const FRAME_FLAG_REFRESH: Duration = Duration::from_secs(1);
/// Refresh period assumed by the `over2` count (a 60 Hz output).
pub const FRAME_REFRESH_MS: f64 = 1000.0 / 60.0;
const FRAME_SAMPLE_CAP: usize = 4096;

/// True when the launcher debug log currently exists (one lstat).
fn probe_debug_enabled() -> bool {
    let test = DEBUG_SINK.with(|slot| slot.borrow().as_ref().map(|sink| sink.enabled.get()));
    test.unwrap_or_else(|| albox_ipc::debuglog::debug_enabled("launcher"))
}

fn frame_ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

fn frame_min_median_max(samples: &[f64]) -> (f64, f64, f64) {
    if samples.is_empty() {
        return (0.0, 0.0, 0.0);
    }
    let mut sorted = samples.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let n = sorted.len();
    let median = if n % 2 == 1 {
        sorted[n / 2]
    } else {
        (sorted[n / 2 - 1] + sorted[n / 2]) / 2.0
    };
    (sorted[0], median, sorted[n - 1])
}

/// Debug-only frame timing for one animation window. The window starts at each
/// `LAUNCHER_ANIM` line and is reported at the `LAUNCHER_IDLE` moment. While the
/// debug log is absent the render notifier reads one cached bool per call and
/// stores nothing; the flag is re-read at most once per second and at
/// `LAUNCHER_ANIM` edges. The interval is `AfterRendering` to `AfterRendering`
/// and so includes the swap throttle; read it together with the compositor's
/// present interval.
pub struct FrameStats {
    enabled: Cell<bool>,
    last_refresh: Cell<Option<Instant>>,
    before: Cell<Option<Instant>>,
    last_after: Cell<Option<Instant>>,
    intervals: RefCell<Vec<f64>>,
    render: RefCell<Vec<f64>>,
    frames: Cell<u64>,
    api: Cell<&'static str>,
}
impl FrameStats {
    pub fn new() -> Self {
        Self {
            enabled: Cell::new(false),
            last_refresh: Cell::new(None),
            before: Cell::new(None),
            last_after: Cell::new(None),
            intervals: RefCell::new(Vec::new()),
            render: RefCell::new(Vec::new()),
            frames: Cell::new(0),
            api: Cell::new("unknown"),
        }
    }
    pub fn enabled(&self) -> bool {
        self.enabled.get()
    }
    /// Frames recorded in the current window.
    pub fn frame_count(&self) -> u64 {
        self.frames.get()
    }
    fn clear(&self) {
        self.before.set(None);
        self.last_after.set(None);
        self.intervals.borrow_mut().clear();
        self.render.borrow_mut().clear();
        self.frames.set(0);
    }
    /// A `LAUNCHER_ANIM` line was written: the flag is known true and a new window starts.
    pub fn start_window(&self, now: Instant) {
        self.enabled.set(true);
        self.last_refresh.set(Some(now));
        self.clear();
    }
    /// A `LAUNCHER_ANIM` line was not written: the log is absent.
    pub fn disable(&self) {
        if self.enabled.replace(false) {
            self.clear();
        }
    }
    /// Re-read the flag from `probe` when at least [`FRAME_FLAG_REFRESH`] has passed.
    pub fn refresh(&self, now: Instant, probe: impl FnOnce() -> bool) {
        let due = match self.last_refresh.get() {
            None => true,
            Some(last) => now.saturating_duration_since(last) >= FRAME_FLAG_REFRESH,
        };
        if !due {
            return;
        }
        self.last_refresh.set(Some(now));
        if probe() {
            self.enabled.set(true);
        } else {
            self.disable();
        }
    }
    pub fn set_api(&self, api: &'static str) {
        if self.api.get() != api {
            self.api.set(api);
        }
    }
    pub fn before_render(&self, now: Instant) {
        if !self.enabled.get() {
            return;
        }
        self.before.set(Some(now));
    }
    pub fn after_render(&self, now: Instant) {
        if !self.enabled.get() {
            return;
        }
        if let Some(before) = self.before.take() {
            let mut render = self.render.borrow_mut();
            if render.len() < FRAME_SAMPLE_CAP {
                render.push(frame_ms(now.saturating_duration_since(before)));
            }
        }
        if let Some(last) = self.last_after.get() {
            let mut intervals = self.intervals.borrow_mut();
            if intervals.len() < FRAME_SAMPLE_CAP {
                intervals.push(frame_ms(now.saturating_duration_since(last)));
            }
        }
        self.last_after.set(Some(now));
        self.frames.set(self.frames.get() + 1);
    }
    /// Take the window's `LAUNCHER_FRAME_STATS` fields (without the tag) and
    /// start over; `None` when no frame was rendered in the window.
    pub fn take_fields(&self) -> Option<String> {
        if !self.enabled.get() || self.frames.get() == 0 {
            return None;
        }
        let (min, median, max) = frame_min_median_max(&self.intervals.borrow());
        let over2 = self
            .intervals
            .borrow()
            .iter()
            .filter(|dt| **dt > 2.0 * FRAME_REFRESH_MS)
            .count();
        let (rmin, rmedian, rmax) = frame_min_median_max(&self.render.borrow());
        let fields = format!(
            " frames={} min_ms={min:.1} median_ms={median:.1} max_ms={max:.1} over2={over2} \
             render_ms_min={rmin:.1} render_ms_median={rmedian:.1} render_ms_max={rmax:.1} api={}",
            self.frames.get(),
            self.api.get()
        );
        self.clear();
        Some(fields)
    }
}
impl Default for FrameStats {
    fn default() -> Self {
        Self::new()
    }
}

/// Feed the window's render phases to `stats`. A renderer without notifier
/// support (software) leaves `api=unknown` and no frames, so no line is written.
pub fn install_frame_notifier(window: &MainWindow, stats: Rc<FrameStats>) {
    let _ = window
        .window()
        .set_rendering_notifier(move |state, api| match state {
            slint::RenderingState::BeforeRendering => {
                if matches!(api, slint::GraphicsAPI::NativeOpenGL { .. }) {
                    stats.set_api("opengl");
                }
                let now = Instant::now();
                stats.refresh(now, probe_debug_enabled);
                stats.before_render(now);
            }
            slint::RenderingState::AfterRendering => stats.after_render(Instant::now()),
            _ => {}
        });
}

/// Debug logging state. The idle timer is created lazily after the first
/// logged event and restarted per logged event; it never exists while the
/// debug log is absent.
pub struct DebugLog {
    timer: RefCell<Option<slint::Timer>>,
    after: Rc<RefCell<String>>,
    drawer_open: Cell<bool>,
    pub frames: Rc<FrameStats>,
}
impl DebugLog {
    fn new() -> Self {
        Self {
            timer: RefCell::new(None),
            after: Rc::new(RefCell::new(String::new())),
            drawer_open: Cell::new(false),
            frames: Rc::new(FrameStats::new()),
        }
    }
    pub fn idle_timer_created(&self) -> bool {
        self.timer.borrow().is_some()
    }
    pub fn log(&self, tag: &str, build: impl FnOnce(&mut String)) {
        let wrote = debug_emit(tag, build);
        if tag == "LAUNCHER_ANIM" {
            if wrote {
                self.frames.start_window(Instant::now());
            } else {
                self.frames.disable();
            }
        }
        if !wrote {
            return;
        }
        *self.after.borrow_mut() = tag.to_string();
        let mut slot = self.timer.borrow_mut();
        if let Some(timer) = slot.as_ref() {
            timer.restart();
            return;
        }
        let timer = slint::Timer::default();
        let after = self.after.clone();
        let frames = self.frames.clone();
        timer.start(
            slint::TimerMode::SingleShot,
            Duration::from_millis(IDLE_MS),
            move || {
                let tag = after.borrow().clone();
                if let Some(fields) = frames.take_fields() {
                    debug_emit("LAUNCHER_FRAME_STATS", |out| out.push_str(&fields));
                }
                debug_emit("LAUNCHER_IDLE", |fields| {
                    fields.push_str(" after=");
                    fields.push_str(&tag);
                });
            },
        );
        *slot = Some(timer);
    }
}

// Five visible tiles per page. Arrow keys cross page boundaries without
// changing the selected dispatcher ID; Up/Down keep the column where possible.
fn page_focus(index: usize, count: usize, direction: Direction) -> usize {
    if count == 0 {
        return 0;
    }
    let index = index.min(count - 1);
    match direction {
        Direction::Left => index.saturating_sub(1),
        Direction::Right => (index + 1).min(count - 1),
        Direction::Up => index.saturating_sub(5),
        Direction::Down => (index + 5).min(count - 1),
    }
}

// Scrollable 5xN grid. Left/Right wrap linearly across the catalog;
// Up/Down move vertically between rows, clamping at the edges.
fn grid_focus(index: usize, count: usize, direction: Direction) -> usize {
    if count == 0 {
        return 0;
    }
    let index = index.min(count - 1);
    match direction {
        Direction::Left => (index + count - 1) % count,
        Direction::Right => (index + 1) % count,
        Direction::Up => {
            if index >= 5 {
                index - 5
            } else {
                index
            }
        }
        Direction::Down => {
            if index + 5 < count {
                index + 5
            } else {
                index
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FocusSection {
    HomeApps,
    HomeWidgets,
    Grid,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HomeSection {
    Apps,
    Widgets,
}

pub fn view_at(views: &slint::VecModel<TileView>, index: usize) -> Option<TileView> {
    views.row_data(index)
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
    pub home_apps_last_focus: Rc<Cell<usize>>,
    pub widget_last_focus: Rc<Cell<usize>>,
    pub grid_last_focus: Rc<Cell<usize>>,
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
}
impl LauncherHandles {
    pub fn log_focus(&self, window: &MainWindow) {
        self.debug.log("LAUNCHER_FOCUS", |fields| {
            let (section, index) = if window.get_hamburger_focused() {
                ("hamburger", 0)
            } else if window.get_grid_view() {
                ("grid", self.state.get())
            } else if window.get_widgets_focused() {
                ("widgets", window.get_widget_focused_index().max(0) as usize)
            } else {
                ("apps", self.state.get())
            };
            fields.push_str(&format!(" section={section} index={index}"));
            if section == "grid" || section == "apps" {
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
    fn focus_key(&self, window: &MainWindow) -> (bool, bool, bool, usize, i32) {
        (
            window.get_hamburger_focused(),
            window.get_grid_view(),
            window.get_widgets_focused(),
            self.state.get(),
            window.get_widget_focused_index(),
        )
    }
    pub fn cancel_hold(&self, window: &MainWindow) {
        self.held.set(false);
        self.hold_fired.set(false);
        self.hold_timer.stop();
        window.set_pressed(false);
    }
    pub fn restore_home_focus(&self, window: &MainWindow) {
        let max_idx = self.tiles.borrow().len().saturating_sub(1);
        let home_idx = self.home_apps_last_focus.get().min(max_idx);
        self.state.set(home_idx);
        window.set_focused_index(home_idx as i32);
        window.set_widget_focused_index(self.widget_last_focus.get() as i32);
        window.set_widgets_focused(self.home_section.get() == HomeSection::Widgets);
    }
    pub fn sync_grid_scroll(&self, window: &MainWindow, index: usize, count: usize) {
        let visible = window.get_grid_visible_rows().max(1) as usize;
        let total_rows = count.div_ceil(5);
        let max_scroll = total_rows.saturating_sub(visible);
        let row = if count == 0 {
            0
        } else {
            index.min(count - 1) / 5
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
        if !was_grid {
            if window.get_widgets_focused() {
                self.home_section.set(HomeSection::Widgets);
            } else {
                self.home_section.set(HomeSection::Apps);
                self.home_apps_last_focus.set(self.state.get());
            }
            // Before grid_view, so the apps row keeps its page during the transition.
            let anchor = self.home_apps_last_focus.get();
            window.set_home_anchor(anchor.min(count.saturating_sub(1)) as i32);
        }
        window.set_grid_view(true);
        window.set_hamburger_focused(false);
        window.set_widgets_focused(false);
        let next = self.grid_last_focus.get().min(count.saturating_sub(1));
        self.state.set(next);
        window.set_focused_index(next as i32);
        self.sync_grid_scroll(window, next, count);
        if !was_grid {
            self.debug
                .log("LAUNCHER_VIEW", |fields| fields.push_str(" view=grid"));
            self.debug.log("LAUNCHER_ANIM", |fields| {
                fields.push_str(" intent=grid_open")
            });
        }
    }
    pub fn exit_grid_to_home(&self, window: &MainWindow) {
        let was_grid = window.get_grid_view();
        if was_grid {
            self.grid_last_focus.set(self.state.get());
            window.set_grid_view(false);
        }
        self.restore_home_focus(window);
        if was_grid {
            self.debug
                .log("LAUNCHER_VIEW", |fields| fields.push_str(" view=home"));
            self.debug.log("LAUNCHER_ANIM", |fields| {
                fields.push_str(" intent=grid_close")
            });
        }
    }
    pub fn apply(&self, window: &MainWindow, update: Update) {
        match update {
            Update::Snapshot { tiles, running } => {
                let home_id = self
                    .tiles
                    .borrow()
                    .get(self.home_apps_last_focus.get())
                    .map(|t| t.id.clone());
                let grid_id = self
                    .tiles
                    .borrow()
                    .get(self.grid_last_focus.get())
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
                let max_idx = self.tiles.borrow().len().saturating_sub(1);
                let next_home = home_id
                    .and_then(|id| self.tiles.borrow().iter().position(|tile| tile.id == id))
                    .unwrap_or_else(|| self.home_apps_last_focus.get().min(max_idx));
                let next_grid = grid_id
                    .and_then(|id| self.tiles.borrow().iter().position(|tile| tile.id == id))
                    .unwrap_or_else(|| self.grid_last_focus.get().min(max_idx));
                self.home_apps_last_focus.set(next_home);
                window.set_home_anchor(next_home as i32);
                self.grid_last_focus.set(next_grid);
                let active = if window.get_grid_view() {
                    next_grid
                } else {
                    next_home
                };
                self.state.set(active);
                window.set_focused_index(active as i32);
                self.sync_grid_scroll(window, next_grid, self.tiles.borrow().len());
                self.cancel_hold(window);
                window.set_mode(MODE_BROWSE);
                window.set_menu_items(menu_model(&[]));
                window.set_side_menu_open(false);
                window.set_hamburger_focused(false);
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
pub fn wire_window(window: &MainWindow, sender: SyncSender<Command>) -> Rc<LauncherHandles> {
    let handles = Rc::new(LauncherHandles {
        tiles: Rc::new(RefCell::new(Vec::new())),
        views: Rc::new(slint::VecModel::default()),
        state: Rc::new(Cell::new(0)),
        home_apps_last_focus: Rc::new(Cell::new(0)),
        widget_last_focus: Rc::new(Cell::new(0)),
        grid_last_focus: Rc::new(Cell::new(0)),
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
    });
    window.set_tiles(handles.views.clone().into());
    window.set_clock_text(local_time_text().into());
    let clock_weak = window.as_weak();
    handles.clock_timer.start(
        slint::TimerMode::Repeated,
        Duration::from_secs(30),
        move || {
            if let Some(w) = clock_weak.upgrade() {
                w.set_clock_text(local_time_text().into());
            }
        },
    );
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
    let held = handles.held.clone();
    let hold_fired = handles.hold_fired.clone();
    {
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
                if direction == Direction::Down {
                    w.set_hamburger_focused(false);
                    match h.pre_hamburger.get() {
                        FocusSection::Grid => {
                            let next = h.grid_last_focus.get().min(count.saturating_sub(1));
                            w.set_grid_view(true);
                            w.set_widgets_focused(false);
                            h.state.set(next);
                            w.set_focused_index(next as i32);
                            h.sync_grid_scroll(&w, next, count);
                        }
                        FocusSection::HomeWidgets => {
                            h.home_section.set(HomeSection::Widgets);
                            h.restore_home_focus(&w);
                        }
                        FocusSection::HomeApps => {
                            if count == 0 {
                                h.home_section.set(HomeSection::Widgets);
                            } else {
                                h.home_section.set(HomeSection::Apps);
                            }
                            h.restore_home_focus(&w);
                        }
                    }
                }
                return;
            }
            if w.get_grid_view() {
                let current = h.state.get().min(count.saturating_sub(1));
                if direction == Direction::Up && (count == 0 || current < 5) {
                    h.pre_hamburger.set(FocusSection::Grid);
                    h.grid_last_focus.set(current);
                    w.set_hamburger_focused(true);
                    return;
                }
                let next = grid_focus(h.state.get(), count, direction);
                h.state.set(next);
                h.grid_last_focus.set(next);
                w.set_focused_index(next as i32);
                h.sync_grid_scroll(&w, next, count);
                if smoke_mode() {
                    if let Some(tile) = h.tiles.borrow().get(next) {
                        println!("LAUNCHER_TILE_SELECTED id={}", tile.id);
                    }
                }
                return;
            }
            if w.get_widgets_focused() {
                match direction {
                    Direction::Left => {
                        let next = h.widget_last_focus.get().saturating_sub(1);
                        h.widget_last_focus.set(next);
                        w.set_widget_focused_index(next as i32);
                    }
                    Direction::Right => {
                        let next = (h.widget_last_focus.get() + 1).min(2);
                        h.widget_last_focus.set(next);
                        w.set_widget_focused_index(next as i32);
                    }
                    Direction::Up => {
                        h.pre_hamburger.set(FocusSection::HomeWidgets);
                        w.set_hamburger_focused(true);
                    }
                    Direction::Down => {
                        if count > 0 {
                            h.home_section.set(HomeSection::Apps);
                            w.set_widgets_focused(false);
                            let next = h.home_apps_last_focus.get().min(count.saturating_sub(1));
                            h.state.set(next);
                            w.set_focused_index(next as i32);
                        }
                    }
                }
                return;
            }
            match direction {
                Direction::Up => {
                    h.home_section.set(HomeSection::Widgets);
                    w.set_widgets_focused(true);
                    w.set_widget_focused_index(h.widget_last_focus.get() as i32);
                }
                Direction::Down => {
                    if let Some(target) = home_down_target(h.state.get(), count) {
                        h.grid_last_focus.set(target);
                        h.enter_grid(&w);
                    }
                }
                Direction::Left | Direction::Right => {
                    let next = page_focus(h.state.get(), count, direction);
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
                before_after.log_focus(&w);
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
    {
        let h = handles.clone();
        let weak = window.as_weak();
        window.on_tile_hovered(move |index| {
            if let Some(w) = weak.upgrade() {
                if w.get_side_menu_open() || w.get_menu_items().row_count() > 0 {
                    return;
                }
                h.cancel_hold(&w);
                w.set_hamburger_focused(false);
                w.set_widgets_focused(false);
                let index = index.max(0) as usize;
                h.state.set(index);
                if w.get_grid_view() {
                    h.grid_last_focus.set(index);
                    h.sync_grid_scroll(&w, index, h.tiles.borrow().len());
                } else {
                    h.home_section.set(HomeSection::Apps);
                    h.home_apps_last_focus.set(index);
                }
                w.set_focused_index(index as i32);
                h.log_focus(&w);
            }
        });
    }
    {
        let h = handles.clone();
        let a = activate.clone();
        let h_window = window.as_weak();
        window.on_tile_clicked(move |index| {
            let index = index.max(0) as usize;
            if let Some(w) = h_window.upgrade() {
                if w.get_side_menu_open() || w.get_menu_items().row_count() > 0 {
                    return;
                }
                w.set_hamburger_focused(false);
                w.set_widgets_focused(false);
                if w.get_grid_view() {
                    h.grid_last_focus.set(index);
                } else {
                    h.home_section.set(HomeSection::Apps);
                    h.home_apps_last_focus.set(index);
                }
            } else {
                return;
            }
            h.state.set(index);
            a(index);
        });
    }
    {
        let h = handles.clone();
        let weak = window.as_weak();
        window.on_tile_scrolled(move |delta| {
            if let Some(w) = weak.upgrade() {
                if w.get_side_menu_open() || w.get_menu_items().row_count() > 0 {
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
                let next = if w.get_grid_view() {
                    grid_focus(h.state.get(), count, direction)
                } else {
                    page_focus(h.state.get(), count, direction)
                };
                h.state.set(next);
                if w.get_grid_view() {
                    h.grid_last_focus.set(next);
                    h.sync_grid_scroll(&w, next, count);
                } else {
                    h.home_section.set(HomeSection::Apps);
                    h.home_apps_last_focus.set(next);
                }
                w.set_focused_index(next as i32);
                h.log_focus(&w);
            }
        });
    }
    {
        let h = handles.clone();
        let weak = window.as_weak();
        window.on_tile_context_menu(move |index| {
            if let Some(w) = weak.upgrade() {
                if w.get_side_menu_open() {
                    return;
                }
                h.cancel_hold(&w);
                w.set_hamburger_focused(false);
                w.set_widgets_focused(false);
                let index = index.max(0) as usize;
                h.state.set(index);
                if w.get_grid_view() {
                    h.grid_last_focus.set(index);
                    h.sync_grid_scroll(&w, index, h.tiles.borrow().len());
                } else {
                    h.home_section.set(HomeSection::Apps);
                    h.home_apps_last_focus.set(index);
                }
                w.set_focused_index(index as i32);
                w.set_side_menu_open(false);
                w.set_menu_items(menu_model(&["Start", "Activate", "Stop", "Status"]));
                w.set_menu_selected(0);
                h.log_focus(&w);
                h.log_menu_open();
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
                } else if w.get_grid_view() {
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
                w.set_hamburger_focused(false);
                h.exit_grid_to_home(&w);
                h.log_focus(&w);
                h.log_drawer(&w);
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
                            h.log_menu_open();
                        }
                    }
                }
            },
        );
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
                        w.set_hamburger_focused(false);
                        h.exit_grid_to_home(&w);
                        h.log_focus(&w);
                    }
                    1 => {
                        h.enter_grid(&w);
                        h.log_focus(&w);
                    }
                    _ => {}
                }
                h.log_drawer(&w);
            }
        });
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
pub fn local_time_text() -> String {
    let now = unsafe { libc::time(std::ptr::null_mut()) };
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let ok = unsafe { libc::localtime_r(&now, &mut tm) };
    if ok.is_null() {
        return "12:00".into();
    }
    format!("{}:{:02}", tm.tm_hour, tm.tm_min)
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
    install_frame_notifier(&window, handles.debug.frames.clone());
    UI_HANDLES.with(|slot| *slot.borrow_mut() = Some(handles));
    window.run()
}
