//! Progress reporting and cooperative cancellation for long-running jobs.
//!
//! Each worker thread reports through a thread-local scope stack, while the UI
//! reads a global map of active jobs. Several jobs can therefore show their own
//! bar at the same time (for example a capture and a backup), and nested helpers
//! such as the payload zipper automatically map their fraction into the stage
//! that is currently running.
//!
//! Every job also owns a cancellation flag and a list of external child
//! processes it started. The GUI can request cancellation by job name; the
//! worker sees [`cancelled`] at its next checkpoint and every registered child
//! process is terminated and reported back to the caller.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

/// Error text returned by a worker that stopped because the user cancelled it.
pub const CANCELLED: &str = "Cancelled by user.";

/// A single active job, as shown in the log panel.
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub job: &'static str,
    pub label: String,
    pub fraction: f32,
    /// Estimated seconds left, once enough progress has been reported.
    pub eta_secs: Option<f64>,
    /// Seconds since the job started.
    pub elapsed_secs: f64,
}

/// One external child process started by a job.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessInfo {
    pub pid: u32,
    pub name: String,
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

struct JobEntry {
    label: String,
    fraction: f32,
    started: Instant,
    cancel: Arc<AtomicBool>,
}

thread_local! {
    static LOCAL: RefCell<ThreadState> = RefCell::new(ThreadState::default());
}

static JOBS: OnceLock<Mutex<BTreeMap<&'static str, JobEntry>>> = OnceLock::new();
static PROCESSES: OnceLock<Mutex<BTreeMap<&'static str, Vec<ProcessInfo>>>> = OnceLock::new();

fn jobs() -> &'static Mutex<BTreeMap<&'static str, JobEntry>> {
    JOBS.get_or_init(|| Mutex::new(BTreeMap::new()))
}

fn processes() -> &'static Mutex<BTreeMap<&'static str, Vec<ProcessInfo>>> {
    PROCESSES.get_or_init(|| Mutex::new(BTreeMap::new()))
}

fn publish(job: &'static str, label: &str, fraction: f32) {
    if let Ok(mut map) = jobs().lock() {
        if let Some(entry) = map.get_mut(job) {
            entry.label = label.to_string();
            entry.fraction = fraction.clamp(0.0, 1.0);
        } else {
            map.insert(
                job,
                JobEntry {
                    label: label.to_string(),
                    fraction: fraction.clamp(0.0, 1.0),
                    started: Instant::now(),
                    cancel: Arc::new(AtomicBool::new(false)),
                },
            );
        }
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
    if let Ok(mut map) = jobs().lock() {
        map.insert(
            job,
            JobEntry {
                label,
                fraction: 0.0,
                started: Instant::now(),
                cancel: Arc::new(AtomicBool::new(false)),
            },
        );
    }
    if let Ok(mut map) = processes().lock() {
        map.remove(job);
    }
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
    if let Ok(mut map) = processes().lock() {
        map.remove(job);
    }
    LOCAL.with(|local| {
        let mut state = local.borrow_mut();
        if state.job == Some(job) {
            *state = ThreadState::default();
        }
    });
}

/// Whether the job running on this thread has been cancelled by the user.
pub fn cancelled() -> bool {
    let job = LOCAL.with(|local| local.borrow().job);
    let Some(job) = job else {
        return false;
    };
    jobs()
        .lock()
        .ok()
        .and_then(|map| {
            map.get(job)
                .map(|entry| entry.cancel.load(Ordering::Relaxed))
        })
        .unwrap_or(false)
}

/// Return the cancellation error when the current job was cancelled.
pub fn check() -> Result<(), String> {
    if cancelled() {
        Err(CANCELLED.to_string())
    } else {
        Ok(())
    }
}

/// Whether `job` is currently registered and has been asked to stop.
pub fn is_cancelled(job: &str) -> bool {
    jobs()
        .lock()
        .ok()
        .and_then(|map| {
            map.iter()
                .find(|(name, _)| **name == job)
                .map(|(_, entry)| entry.cancel.load(Ordering::Relaxed))
        })
        .unwrap_or(false)
}

/// Whether `job` is still running on a worker thread.
pub fn is_active(job: &str) -> bool {
    jobs()
        .lock()
        .ok()
        .map(|map| map.contains_key(job))
        .unwrap_or(false)
}

/// Register an external child process with the job running on this thread, so
/// cancelling the job terminates it as well.
pub fn register_process(pid: u32, name: impl Into<String>) {
    let job = LOCAL.with(|local| local.borrow().job);
    let Some(job) = job else {
        return;
    };
    let info = ProcessInfo {
        pid,
        name: name.into(),
    };
    if let Ok(mut map) = processes().lock() {
        let list = map.entry(job).or_default();
        if !list.iter().any(|p| p.pid == info.pid) {
            list.push(info);
        }
    }
}

/// Forget a child process once it has exited.
pub fn unregister_process(pid: u32) {
    if let Ok(mut map) = processes().lock() {
        for list in map.values_mut() {
            list.retain(|p| p.pid != pid);
        }
    }
}

/// Ask `job` to stop and terminate every external process it registered.
/// Returns the processes that were terminated so the caller can report them.
pub fn cancel(job: &str) -> Vec<ProcessInfo> {
    if let Ok(map) = jobs().lock() {
        if let Some((_, entry)) = map.iter().find(|(name, _)| **name == job) {
            entry.cancel.store(true, Ordering::Relaxed);
        }
    }
    let running: Vec<ProcessInfo> = processes()
        .lock()
        .ok()
        .and_then(|map| {
            map.iter()
                .find(|(name, _)| **name == job)
                .map(|(_, list)| list.clone())
        })
        .unwrap_or_default();
    let mut stopped = Vec::new();
    for process in running {
        terminate_process(process.pid);
        stopped.push(process);
    }
    stopped
}

#[cfg(windows)]
fn terminate_process(pid: u32) {
    if pid == 0 {
        return;
    }
    unsafe {
        use winapi::um::handleapi::CloseHandle;
        use winapi::um::processthreadsapi::{OpenProcess, TerminateProcess};
        use winapi::um::winnt::PROCESS_TERMINATE;
        let handle = OpenProcess(PROCESS_TERMINATE, 0, pid);
        if !handle.is_null() {
            TerminateProcess(handle, 1);
            CloseHandle(handle);
        }
    }
}

#[cfg(not(windows))]
fn terminate_process(pid: u32) {
    let _ = pid;
}

/// Active jobs, ordered by their stable key.
pub fn snapshots() -> Vec<Snapshot> {
    let Ok(map) = jobs().lock() else {
        return Vec::new();
    };
    map.iter()
        .map(|(job, entry)| {
            let elapsed_secs = entry.started.elapsed().as_secs_f64();
            let fraction = entry.fraction.clamp(0.0, 1.0);
            // Only estimate once there is enough movement that the projection
            // is meaningful; before that the label says it is still estimating.
            let eta_secs = if fraction >= 0.02 && fraction < 1.0 && elapsed_secs >= 0.4 {
                Some((elapsed_secs * (1.0 - fraction as f64) / fraction as f64).max(0.0))
            } else {
                None
            };
            Snapshot {
                job,
                label: entry.label.clone(),
                fraction,
                eta_secs,
                elapsed_secs,
            }
        })
        .collect()
}

/// Whether any job is still running.
pub fn any() -> bool {
    jobs().lock().map(|map| !map.is_empty()).unwrap_or(false)
}

/// Format seconds as a short clock-like duration, for example `45 s` or
/// `2 dəq 05 san` is handled by the localization layer; this helper returns a
/// language-neutral `M:SS` / `H:MM:SS` / `Ns` form.
pub fn format_duration(secs: f64) -> String {
    let total = secs.max(0.0).round() as u64;
    if total >= 3600 {
        format!(
            "{}:{:02}:{:02}",
            total / 3600,
            (total % 3600) / 60,
            total % 60
        )
    } else if total >= 60 {
        format!("{}:{:02}", total / 60, total % 60)
    } else {
        format!("{}s", total)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_progress_and_finishes_cleanly() {
        begin("test_job", "Testing");
        set(0.5, "Halfway");
        let snaps = snapshots();
        let snap = snaps.iter().find(|s| s.job == "test_job").unwrap();
        assert_eq!(snap.label, "Halfway");
        assert!((snap.fraction - 0.5).abs() < 0.001);
        finish("test_job");
        assert!(!snapshots().iter().any(|s| s.job == "test_job"));
    }

    #[test]
    fn cancel_marks_the_job_and_reports_registered_processes() {
        begin("test_cancel_job", "Testing cancellation");
        assert!(is_active("test_cancel_job"));
        assert!(!cancelled());
        // Pid 0 is never terminated, so this is safe on any machine while
        // still exercising the reporting path.
        register_process(0, "fake-process.exe");
        let stopped = cancel("test_cancel_job");
        assert_eq!(stopped.len(), 1);
        assert_eq!(stopped[0].name, "fake-process.exe");
        assert!(cancelled());
        assert!(check().is_err());
        finish("test_cancel_job");
        assert!(!is_active("test_cancel_job"));
        assert!(!cancelled());
    }

    #[test]
    fn formats_short_and_long_durations() {
        assert_eq!(format_duration(9.2), "9s");
        assert_eq!(format_duration(65.0), "1:05");
        assert_eq!(format_duration(3661.0), "1:01:01");
    }
}
