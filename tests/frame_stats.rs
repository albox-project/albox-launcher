//! Unit tests for the debug-only launcher frame statistics.
use std::cell::Cell;
use std::time::{Duration, Instant};

use albox_launcher::debug::{renderer_fields, FrameStats, FRAME_FLAG_REFRESH, GL_RENDERER_NAME};

fn at(base: Instant, millis: u64) -> Instant {
    base + Duration::from_millis(millis)
}

#[test]
fn frame_stats_text_is_exact() {
    let base = Instant::now();
    let stats = FrameStats::new();
    stats.start_window(base);
    stats.set_api("opengl");
    // Frames: before/after pairs; render 2, 4, 10 ms; after stamps 10, 30, 130.
    for (before, after) in [(8u64, 10u64), (26, 30), (120, 130)] {
        stats.before_render(at(base, before));
        stats.after_render(at(base, after));
    }
    // Intervals 20 and 100 ms -> min 20.0, median 60.0, max 100.0, over2 = 1 (> 33.3).
    let fields = stats.take_fields().expect("stats");
    assert_eq!(
        fields,
        " frames=3 min_ms=20.0 median_ms=60.0 max_ms=100.0 over2=1 \
         render_ms_min=2.0 render_ms_median=4.0 render_ms_max=10.0 api=opengl"
    );
    // Line grammar once the tag and t_ms are added by the sink.
    let line = format!("LAUNCHER_FRAME_STATS{fields} t_ms=5");
    for field in line.split(' ').skip(1) {
        let (key, value) = field.split_once('=').expect(field);
        assert!(!value.is_empty() && !value.contains(['<', '>']));
        assert!(key
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'));
    }
    assert!(line.rsplit(' ').next().unwrap().starts_with("t_ms="));
    // Taking the window starts over: nothing to report until new frames arrive.
    assert!(stats.take_fields().is_none());
}

#[test]
fn window_resets_at_each_animation_line() {
    let base = Instant::now();
    let stats = FrameStats::new();
    stats.start_window(base);
    stats.before_render(at(base, 1));
    stats.after_render(at(base, 3));
    stats.start_window(at(base, 10));
    assert!(
        stats.take_fields().is_none(),
        "frames before the anim line are dropped"
    );
    stats.before_render(at(base, 20));
    stats.after_render(at(base, 21));
    let fields = stats.take_fields().unwrap();
    assert!(fields.starts_with(" frames=1 min_ms=0.0"), "{fields}");
}

#[test]
fn flag_false_costs_nothing_over_10000_frames() {
    let base = Instant::now();
    let stats = FrameStats::new();
    let probes = Cell::new(0u32);
    // The first render notification probes once; the file is absent.
    stats.refresh(base, || {
        probes.set(probes.get() + 1);
        false
    });
    assert!(!stats.enabled());
    for i in 0..10_000u64 {
        stats.before_render(at(base, i % 900));
        stats.after_render(at(base, i % 900 + 1));
    }
    assert_eq!(
        stats.frame_count(),
        0,
        "no sample stored while the flag is false"
    );
    assert!(
        stats.take_fields().is_none(),
        "nothing recorded while the flag is false"
    );
    assert_eq!(probes.get(), 1, "hot path never probes");
}

#[test]
fn flag_refresh_at_most_once_per_second() {
    let base = Instant::now();
    let stats = FrameStats::new();
    let probes = Cell::new(0u32);
    let file = Cell::new(false);
    // 5 s of 16 ms frames.
    for i in 0..313u64 {
        stats.refresh(at(base, i * 16), || {
            probes.set(probes.get() + 1);
            file.get()
        });
    }
    assert!((5..=6).contains(&probes.get()), "probes: {}", probes.get());
    file.set(true);
    stats.refresh(at(base, 312 * 16 + 16), || file.get());
    assert!(!stats.enabled(), "enable inside the second is not seen");
    stats.refresh(
        at(base, 312 * 16) + FRAME_FLAG_REFRESH + Duration::from_millis(1),
        || file.get(),
    );
    assert!(stats.enabled());
    file.set(false);
    stats.refresh(at(base, 312 * 16) + FRAME_FLAG_REFRESH * 3, || file.get());
    assert!(!stats.enabled(), "disabling drops the window");
}

#[test]
fn renderer_line_names_the_renderer_and_the_gpu() {
    assert_eq!(
        renderer_fields(Some("Mali-G31 (Panfrost)")),
        format!(
            " renderer={GL_RENDERER_NAME} api=opengl gl_renderer=\"Mali-G31 (Panfrost)\" gpu=yes"
        )
    );
    // Either name alone is the GPU.
    for gpu in ["Mali-G31", "Panfrost"] {
        assert!(renderer_fields(Some(gpu)).ends_with("gpu=yes"), "{gpu}");
    }
    for cpu in ["softpipe", "llvmpipe (LLVM 17.0.6, 128 bits)"] {
        assert!(renderer_fields(Some(cpu)).ends_with("gpu=no"), "{cpu}");
    }
    assert_eq!(
        renderer_fields(None),
        format!(" renderer={GL_RENDERER_NAME} api=other")
    );
}
