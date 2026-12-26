//! Debug event logging and per-animation frame timing statistics.

use crate::MainWindow;
use slint::ComponentHandle;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Delay after the last logged event before emitting `LAUNCHER_IDLE`.
pub const IDLE_MS: u64 = 450;
/// How often the cached debug flag may be re-read from the sink.
pub const FRAME_FLAG_REFRESH: Duration = Duration::from_secs(1);
/// Refresh period assumed by the `over2` count (a 60 Hz output).
pub const FRAME_REFRESH_MS: f64 = 1000.0 / 60.0;
const FRAME_SAMPLE_CAP: usize = 4096;

/// Test seam: when installed, debug lines go to `lines` (without the `t_ms`
/// field) while `enabled` is true, instead of the albox-ipc debug sink.
pub struct DebugSink {
    pub enabled: Rc<Cell<bool>>,
    pub lines: Rc<RefCell<Vec<String>>>,
}

thread_local! {
    static DEBUG_SINK: RefCell<Option<DebugSink>> = const { RefCell::new(None) };
}

/// Install or clear the test debug sink for the current thread.
pub fn set_debug_sink(sink: Option<DebugSink>) {
    DEBUG_SINK.with(|slot| *slot.borrow_mut() = sink);
}

/// Writes one debug line to `launcher.log` and reports whether it was written.
/// `build` appends the ` key=value` fields and runs only when the line is
/// written; it must not call back into the debug sink.
pub(crate) fn debug_emit(tag: &str, build: impl FnOnce(&mut String)) -> bool {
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
    sorted.sort_by(f64::total_cmp);
    let n = sorted.len();
    let median = if n % 2 == 1 {
        sorted[n / 2]
    } else {
        (sorted[n / 2 - 1] + sorted[n / 2]) / 2.0
    };
    (sorted[0], median, sorted[n - 1])
}

/// Debug-only frame timing for one animation window.
///
/// The window starts at each `LAUNCHER_ANIM` line and is reported at the
/// `LAUNCHER_IDLE` moment. While the debug log is absent the render notifier
/// reads one cached bool per call and stores nothing; the flag is re-read at
/// most once per second and at `LAUNCHER_ANIM` edges.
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
    #[must_use]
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

    #[must_use]
    pub fn enabled(&self) -> bool {
        self.enabled.get()
    }

    /// Frames recorded in the current window.
    #[must_use]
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
    #[must_use]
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

/// The GL renderer compiled into this build. With Skia compiled in, Slint's
/// default chain picks Skia, so a GL frame is Skia's.
pub const GL_RENDERER_NAME: &str = if cfg!(feature = "renderer-skia-opengl") {
    "skia"
} else {
    "femtovg"
};

/// The `LAUNCHER_RENDERER` fields (without the tag) for a GL frame whose
/// GL_RENDERER is `gl_renderer`; `None` for a frame that is not OpenGL.
#[must_use]
pub fn renderer_fields(gl_renderer: Option<&str>) -> String {
    match gl_renderer {
        Some(renderer) => {
            let lower = renderer.to_ascii_lowercase();
            let gpu = lower.contains("panfrost") || lower.contains("mali");
            format!(
                " renderer={GL_RENDERER_NAME} api=opengl gl_renderer=\"{renderer}\" gpu={}",
                if gpu { "yes" } else { "no" }
            )
        }
        None => format!(" renderer={GL_RENDERER_NAME} api=other"),
    }
}

/// GL_RENDERER of the current context; "?" when unreadable.
fn gl_renderer_string(
    get_proc_address: &dyn Fn(&std::ffi::CStr) -> *const std::ffi::c_void,
) -> String {
    type GetString = unsafe extern "system" fn(u32) -> *const std::ffi::c_char;
    let ptr = get_proc_address(c"glGetString");
    if ptr.is_null() {
        return "?".into();
    }
    // SAFETY: glGetString has this signature in every GL and GLES version, and
    // BeforeRendering runs with the window's GL context current.
    let get = unsafe { std::mem::transmute::<*const std::ffi::c_void, GetString>(ptr) };
    // SAFETY: as above; a non-null result is a static NUL-terminated string.
    let s = unsafe { get(0x1F01) };
    if s.is_null() {
        return "?".into();
    }
    // SAFETY: checked non-null, NUL-terminated (GL spec).
    unsafe { std::ffi::CStr::from_ptr(s) }
        .to_string_lossy()
        .into_owned()
}

/// Feed the window's render phases to `stats`. A renderer without notifier
/// support (software) leaves `api=unknown` and no frames, so no line is written.
pub fn install_frame_notifier(window: &MainWindow, stats: Rc<FrameStats>) {
    let mut renderer: Option<String> = None;
    let mut logged = false;
    let _ = window
        .window()
        .set_rendering_notifier(move |state, api| match state {
            slint::RenderingState::BeforeRendering => {
                if matches!(api, slint::GraphicsAPI::NativeOpenGL { .. }) {
                    stats.set_api("opengl");
                }
                let now = Instant::now();
                stats.refresh(now, probe_debug_enabled);
                if !logged && stats.enabled() {
                    let fields = renderer.get_or_insert_with(|| match api {
                        slint::GraphicsAPI::NativeOpenGL { get_proc_address } => {
                            renderer_fields(Some(&gl_renderer_string(get_proc_address)))
                        }
                        _ => renderer_fields(None),
                    });
                    logged = debug_emit("LAUNCHER_RENDERER", |out| out.push_str(fields));
                }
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
    pub(crate) drawer_open: Cell<bool>,
    pub frames: Rc<FrameStats>,
}

impl DebugLog {
    #[must_use]
    pub fn new() -> Self {
        Self {
            timer: RefCell::new(None),
            after: Rc::new(RefCell::new(String::new())),
            drawer_open: Cell::new(false),
            frames: Rc::new(FrameStats::new()),
        }
    }

    #[must_use]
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

impl Default for DebugLog {
    fn default() -> Self {
        Self::new()
    }
}
