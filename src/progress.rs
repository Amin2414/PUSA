//! Progress reporting for long-running jobs.
//!
//! Each worker thread reports through a thread-local scope stack, while the UI
//! reads a global map of active jobs. Several jobs can therefore show their own
//! bar at the same time (for example a capture and a backup), and nested helpers
//! such as the payload zipper automatically map their fraction into the stage
//! that is currently running.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock};

/// A single active job, as shown in the log panel.
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub job: &'static str,
    pub label: String,
    pub fraction: f32,
}

struct Frame {
    start: f32,
    span: f32,
}

#[derive(Default)]
struct ThreadState {
    job: Option<&'static str>,
    frames: Vec<Frame>,
}

thread_local! {
    static LOCAL: RefCell<ThreadState> = RefCell::new(ThreadState::default());
}

static JOBS: OnceLock<Mutex<BTreeMap<&'static str, Snapshot>>> = OnceLock::new();

fn jobs() -> &'static Mutex<BTreeMap<&'static str, Snapshot>> {
    JOBS.get_or_init(|| Mutex::new(BTreeMap::new()))
}

fn publish(job: &'static str, label: &str, fraction: f32) {
    if let Ok(mut map) = jobs().lock() {
        map.insert(
            job,
            Snapshot {
                job,
                label: label.to_string(),
                fraction: fraction.clamp(0.0, 1.0),
            },
        );
    }
}

/// Start (or replace) the job owned by the current thread.
pub fn begin(job: &'static str, label: impl Into<String>) {
    let label = label.into();
    LOCAL.with(|local| {
        let mut state = local.borrow_mut();
        state.job = Some(job);
        state.frames.clear();
        state.frames.push(Frame {
            start: 0.0,
            span: 1.0,
        });
    });
    publish(job, &label, 0.0);
}

/// Report progress within the innermost scope of the current job.
pub fn set(fraction: f32, label: impl Into<String>) {
    let label = label.into();
    let update = LOCAL.with(|local| {
        let state = local.borrow();
        let job = state.job?;
        let frame = state.frames.last()?;
        Some((job, frame.start + frame.span * fraction.clamp(0.0, 1.0)))
    });
    if let Some((job, overall)) = update {
        publish(job, &label, overall);
    }
}

/// Run `f` with a sub-range of the current job's progress. Nested `set` calls
/// are mapped into `[base, base + span]` of the parent scope.
pub fn scope<R>(label: impl Into<String>, base: f32, span: f32, f: impl FnOnce() -> R) -> R {
    let label = label.into();
    let pushed = LOCAL.with(|local| -> Option<(&'static str, f32)> {
        let mut state = local.borrow_mut();
        let job = state.job?;
        let parent = state.frames.last()?;
        let start = parent.start + parent.span * base.clamp(0.0, 1.0);
        let width = parent.span * span.clamp(0.0, 1.0);
        state.frames.push(Frame { start, span: width });
        Some((job, start))
    });
    if let Some((job, start)) = pushed {
        publish(job, &label, start);
    }
    let result = f();
    LOCAL.with(|local| {
        local.borrow_mut().frames.pop();
    });
    result
}

/// Remove the job from the UI and clear this thread's scope stack.
pub fn finish(job: &'static str) {
    if let Ok(mut map) = jobs().lock() {
        map.remove(job);
    }
    LOCAL.with(|local| {
        let mut state = local.borrow_mut();
        if state.job == Some(job) {
            *state = ThreadState::default();
        }
    });
}

/// Active jobs, ordered by their stable key.
pub fn snapshots() -> Vec<Snapshot> {
    jobs()
        .lock()
        .map(|map| map.values().cloned().collect())
        .unwrap_or_default()
}

/// Whether any job is still running.
pub fn any() -> bool {
    jobs().lock().map(|map| !map.is_empty()).unwrap_or(false)
}
