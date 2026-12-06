//! Background job execution with cancellation and progress reporting.
//!
//! Provides [`JobRunner`] and [`JobHandle`] for running comparison, sync,
//! and merge operations off the main thread without blocking.

#![forbid(unsafe_code)]

use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use crate::folder_merge::{FolderMerge, apply_tree_merge_cancellable, plan_tree_merge_cancellable};
use crate::sync::{SyncPlanner, apply_sync_cancellable, plan_sync_with_compare_cancellable};
use crate::{
    Error, FolderComparison, FolderOptions, Result, SyncOptions, SyncPlan, SyncReport,
    TreeMergePlan, TreeMergeReport, compare_folders_cancellable,
};

pub use crate::folder::{FolderStatusCounts, FolderTreeNode};

/// Maximum number of recent progress updates retained in the bounded queue.
const MAX_PROGRESS_HISTORY: usize = 64;

/// A thread-safe cancellation token.
#[derive(Debug, Clone, Default)]
pub struct CancellationToken(Arc<AtomicBool>);

impl CancellationToken {
    /// Creates a new cancellation token.
    pub fn new() -> Self {
        Self(Arc::new(AtomicBool::new(false)))
    }

    /// Signals cancellation.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    /// Checks if cancellation has been requested.
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }

    /// Borrows the underlying `AtomicBool`.
    pub fn as_atomic(&self) -> &AtomicBool {
        &self.0
    }

    /// Clones the inner `Arc<AtomicBool>`.
    pub fn arc_atomic(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.0)
    }
}

/// Lifecycle status of a background job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum JobStatus {
    /// The job is currently queued or executing on a background thread.
    #[default]
    Running,
    /// The job completed successfully.
    Completed,
    /// The job failed with an error or panicked.
    Failed,
    /// The job was cancelled.
    Cancelled,
}

/// Ensures a background worker thread that unwinds never leaves `status` stuck at `Running`.
struct PanicStatusGuard {
    status: Arc<Mutex<JobStatus>>,
    finished: bool,
}

impl Drop for PanicStatusGuard {
    fn drop(&mut self) {
        if !self.finished
            && let Ok(mut lock) = self.status.lock()
        {
            *lock = JobStatus::Failed;
        }
    }
}

/// Progress update sent from a running background job.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct JobProgress {
    /// Items processed so far.
    pub current: usize,
    /// Estimated total items, if known.
    pub total: Option<usize>,
    /// Human-readable description of current work.
    pub message: String,
}

impl JobProgress {
    /// Creates a new progress update.
    pub fn new(current: usize, total: Option<usize>, message: impl Into<String>) -> Self {
        Self {
            current,
            total,
            message: message.into(),
        }
    }

    /// Computes the percentage completed (0.0 to 100.0), clamped if total is known.
    pub fn percentage(&self) -> Option<f32> {
        self.total.map(|tot| {
            if tot == 0 {
                100.0
            } else {
                let p = (self.current as f32 / tot as f32) * 100.0;
                p.clamp(0.0, 100.0)
            }
        })
    }

    /// Computes the fraction completed (0.0 to 1.0), clamped if total is known.
    pub fn fraction(&self) -> Option<f64> {
        self.total.map(|tot| {
            if tot == 0 {
                1.0
            } else {
                let f = self.current as f64 / tot as f64;
                f.clamp(0.0, 1.0)
            }
        })
    }

    /// Checks if progress is complete (current >= total).
    pub fn is_complete(&self) -> bool {
        self.total.is_some_and(|tot| self.current >= tot)
    }
}

/// A handle to a background job executing on a dedicated thread.
pub struct JobHandle<T> {
    cancel_flag: Arc<AtomicBool>,
    thread: Option<JoinHandle<Result<T>>>,
    latest_progress: Arc<Mutex<Option<JobProgress>>>,
    progress_history: Arc<Mutex<VecDeque<JobProgress>>>,
    status: Arc<Mutex<JobStatus>>,
}

impl<T> JobHandle<T> {
    /// Requests cancellation of the background job.
    pub fn cancel(&self) {
        self.cancel_flag.store(true, Ordering::SeqCst);
    }

    /// Checks if cancellation has been requested.
    pub fn is_cancelled(&self) -> bool {
        self.cancel_flag.load(Ordering::Relaxed)
    }

    /// Returns the cancellation flag for passing to cancellable operations.
    pub fn cancel_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.cancel_flag)
    }

    /// Checks whether the background thread has finished executing.
    pub fn is_finished(&self) -> bool {
        self.thread.as_ref().is_none_or(JoinHandle::is_finished)
    }

    /// Returns the current lifecycle status of the job.
    pub fn status(&self) -> JobStatus {
        if self.is_cancelled() && !self.is_finished() {
            return JobStatus::Cancelled;
        }
        match self.status.lock() {
            Ok(guard) => *guard,
            Err(_) => JobStatus::Failed,
        }
    }

    /// Checks whether the job is currently running.
    pub fn is_running(&self) -> bool {
        self.status() == JobStatus::Running
    }

    /// Checks whether the job completed successfully.
    pub fn is_completed(&self) -> bool {
        self.status() == JobStatus::Completed
    }

    /// Checks whether the job failed or encountered an error.
    pub fn is_failed(&self) -> bool {
        self.status() == JobStatus::Failed
    }

    /// Reads the latest reported progress, if any.
    pub fn progress(&self) -> Option<JobProgress> {
        match self.latest_progress.lock() {
            Ok(guard) => guard.clone(),
            Err(_) => None,
        }
    }

    /// Polls the next progress update from the bounded history queue.
    pub fn poll_progress(&self) -> Option<JobProgress> {
        match self.progress_history.lock() {
            Ok(mut guard) => guard.pop_front(),
            Err(_) => None,
        }
    }

    /// Non-blocking poll of the next progress update from the bounded queue.
    pub fn try_recv_progress(&self) -> Option<JobProgress> {
        self.poll_progress()
    }

    /// Returns the number of progress updates currently buffered in the queue.
    pub fn progress_queue_len(&self) -> usize {
        match self.progress_history.lock() {
            Ok(guard) => guard.len(),
            Err(_) => 0,
        }
    }

    /// Drains all buffered progress updates from the bounded queue.
    pub fn drain_progress(&self) -> Vec<JobProgress> {
        match self.progress_history.lock() {
            Ok(mut guard) => {
                let mut items = Vec::new();
                while let Some(item) = guard.pop_front() {
                    items.push(item);
                }
                items
            }
            Err(_) => Vec::new(),
        }
    }

    /// Returns a copy of the current bounded progress history.
    pub fn progress_history(&self) -> Vec<JobProgress> {
        match self.progress_history.lock() {
            Ok(guard) => guard.iter().cloned().collect(),
            Err(_) => Vec::new(),
        }
    }

    /// Waits for the job to complete and returns its result.
    ///
    /// # Errors
    ///
    /// Returns the underlying operation error; a worker thread that
    /// panicked, failed to spawn, or could not be joined becomes a
    /// structured [`Error::Io`] ("background-job"), never a panic
    /// and never a misleading [`Error::Cancelled`].
    pub fn join(mut self) -> Result<T> {
        let Some(thread) = self.thread.take() else {
            return Err(Error::Io {
                path: "background-job".to_string(),
                source: std::io::Error::other("worker thread failed to spawn"),
            });
        };
        match thread.join() {
            Ok(res) => res,
            Err(_) => Err(Error::Io {
                path: "background-job".to_string(),
                source: std::io::Error::other("worker thread panicked"),
            }),
        }
    }
}

/// A runner that spawns background tasks with cancellation and progress reporting.
#[derive(Debug, Default, Clone)]
pub struct JobRunner;

impl JobRunner {
    /// Creates a new `JobRunner`.
    pub const fn new() -> Self {
        Self
    }

    /// Spawns a closure on a background worker thread with a cancellation flag and progress callback.
    pub fn spawn<T, F>(work: F) -> JobHandle<T>
    where
        T: Send + 'static,
        F: FnOnce(Arc<AtomicBool>, Arc<dyn Fn(JobProgress) + Send + Sync>) -> Result<T>
            + Send
            + 'static,
    {
        Self::spawn_with_name("autocompare-job", work)
    }

    /// Spawns a named worker thread with a cancellation flag and progress callback.
    pub fn spawn_with_name<T, F>(name: &str, work: F) -> JobHandle<T>
    where
        T: Send + 'static,
        F: FnOnce(Arc<AtomicBool>, Arc<dyn Fn(JobProgress) + Send + Sync>) -> Result<T>
            + Send
            + 'static,
    {
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let cancel_for_thread = Arc::clone(&cancel_flag);
        let latest_progress = Arc::new(Mutex::new(None));
        let progress_state = Arc::clone(&latest_progress);
        let progress_history = Arc::new(Mutex::new(VecDeque::new()));
        let history_state = Arc::clone(&progress_history);
        let status = Arc::new(Mutex::new(JobStatus::Running));
        let status_for_thread = Arc::clone(&status);

        let progress_fn: Arc<dyn Fn(JobProgress) + Send + Sync> =
            Arc::new(move |p: JobProgress| {
                if let Ok(mut lock) = progress_state.lock() {
                    *lock = Some(p.clone());
                }
                if let Ok(mut h_lock) = history_state.lock() {
                    if h_lock.len() >= MAX_PROGRESS_HISTORY {
                        let _ = h_lock.pop_front();
                    }
                    h_lock.push_back(p);
                }
            });

        let thread_builder = thread::Builder::new().name(name.to_string());
        let thread_handle = thread_builder.spawn(move || {
            let mut guard = PanicStatusGuard {
                status: Arc::clone(&status_for_thread),
                finished: false,
            };
            let res = work(cancel_for_thread, progress_fn);
            if let Ok(mut lock) = status_for_thread.lock() {
                *lock = match &res {
                    Ok(_) => JobStatus::Completed,
                    Err(Error::Cancelled) => JobStatus::Cancelled,
                    Err(_) => JobStatus::Failed,
                };
            }
            guard.finished = true;
            res
        });

        let thread = match thread_handle {
            Ok(h) => Some(h),
            Err(_) => {
                if let Ok(mut lock) = status.lock() {
                    *lock = JobStatus::Failed;
                }
                None
            }
        };

        JobHandle {
            cancel_flag,
            thread,
            latest_progress,
            progress_history,
            status,
        }
    }

    /// Spawns a background task with an external cancellation token.
    pub fn spawn_with_token<T, F>(token: CancellationToken, work: F) -> JobHandle<T>
    where
        T: Send + 'static,
        F: FnOnce(Arc<AtomicBool>, Arc<dyn Fn(JobProgress) + Send + Sync>) -> Result<T>
            + Send
            + 'static,
    {
        let cancel_flag = token.arc_atomic();
        let cancel_for_thread = Arc::clone(&cancel_flag);
        let latest_progress = Arc::new(Mutex::new(None));
        let progress_state = Arc::clone(&latest_progress);
        let progress_history = Arc::new(Mutex::new(VecDeque::new()));
        let history_state = Arc::clone(&progress_history);
        let status = Arc::new(Mutex::new(JobStatus::Running));
        let status_for_thread = Arc::clone(&status);

        let progress_fn: Arc<dyn Fn(JobProgress) + Send + Sync> =
            Arc::new(move |p: JobProgress| {
                if let Ok(mut lock) = progress_state.lock() {
                    *lock = Some(p.clone());
                }
                if let Ok(mut h_lock) = history_state.lock() {
                    if h_lock.len() >= MAX_PROGRESS_HISTORY {
                        let _ = h_lock.pop_front();
                    }
                    h_lock.push_back(p);
                }
            });

        let thread_builder = thread::Builder::new().name("autocompare-job".to_string());
        let thread_handle = thread_builder.spawn(move || {
            let mut guard = PanicStatusGuard {
                status: Arc::clone(&status_for_thread),
                finished: false,
            };
            let res = work(cancel_for_thread, progress_fn);
            if let Ok(mut lock) = status_for_thread.lock() {
                *lock = match &res {
                    Ok(_) => JobStatus::Completed,
                    Err(Error::Cancelled) => JobStatus::Cancelled,
                    Err(_) => JobStatus::Failed,
                };
            }
            guard.finished = true;
            res
        });

        let thread = match thread_handle {
            Ok(h) => Some(h),
            Err(_) => {
                if let Ok(mut lock) = status.lock() {
                    *lock = JobStatus::Failed;
                }
                None
            }
        };

        JobHandle {
            cancel_flag,
            thread,
            latest_progress,
            progress_history,
            status,
        }
    }

    /// Spawns a background job executing both planning and application for a `SyncPlanner`.
    pub fn spawn_sync_run(planner: SyncPlanner) -> JobHandle<SyncReport> {
        Self::spawn_with_name("autocompare-sync-run", move |cancel, progress| {
            progress(JobProgress::new(0, None, "Starting sync dry run..."));
            let plan = planner.dry_run()?;
            let total = plan.steps.len();
            progress(JobProgress::new(0, Some(total), "Applying sync..."));
            if cancel.load(Ordering::Relaxed) {
                return Err(Error::Cancelled);
            }
            let prog_cb = {
                let p = Arc::clone(&progress);
                move |done: usize, tot: usize, rel: &str| {
                    p(JobProgress::new(done, Some(tot), format!("Syncing {rel}")));
                }
            };
            let report = apply_sync_cancellable(
                planner.left(),
                planner.right(),
                &plan,
                Some(&cancel),
                Some(&prog_cb),
            )?;
            progress(JobProgress::new(
                report.copied.saturating_add(report.deleted),
                Some(total),
                "Sync run complete",
            ));
            Ok(report)
        })
    }

    /// Spawns a background job executing both planning and application for a `FolderMerge`.
    pub fn spawn_folder_merge_run(
        merge: FolderMerge,
        output: impl AsRef<Path>,
    ) -> JobHandle<TreeMergeReport> {
        let out = output.as_ref().to_path_buf();
        Self::spawn_with_name("autocompare-merge-run", move |cancel, progress| {
            progress(JobProgress::new(0, None, "Starting folder merge plan..."));
            let plan = merge.plan()?;
            let total = plan.steps.len();
            progress(JobProgress::new(0, Some(total), "Applying folder merge..."));
            if cancel.load(Ordering::Relaxed) {
                return Err(Error::Cancelled);
            }
            let prog_cb = {
                let p = Arc::clone(&progress);
                move |done: usize, tot: usize, rel: &str| {
                    p(JobProgress::new(done, Some(tot), format!("Merging {rel}")));
                }
            };
            let report = apply_tree_merge_cancellable(
                merge.left(),
                merge.right(),
                &plan,
                &out,
                Some(&cancel),
                Some(&prog_cb),
            )?;
            progress(JobProgress::new(
                report.written.saturating_add(report.dirs_created),
                Some(total),
                "Folder merge run complete",
            ));
            Ok(report)
        })
    }

    /// Spawns a background cancellable folder comparison job.
    pub fn spawn_folder_compare(
        left: impl AsRef<Path>,
        right: impl AsRef<Path>,
        opts: FolderOptions,
    ) -> JobHandle<FolderComparison> {
        let left = left.as_ref().to_path_buf();
        let right = right.as_ref().to_path_buf();
        Self::spawn(move |cancel, progress| {
            progress(JobProgress::new(0, None, "Starting folder compare..."));
            let res = compare_folders_cancellable(&left, &right, &opts, &cancel)?;
            progress(JobProgress::new(
                res.entries.len(),
                Some(res.entries.len()),
                "Folder compare complete",
            ));
            Ok(res)
        })
    }

    /// Spawns a background cancellable folder comparison over two
    /// virtual filesystems (LocalFs, Zip, snapshots).
    pub fn spawn_vfs_folder_compare(
        left: std::sync::Arc<dyn autocompare_vfs::Vfs>,
        right: std::sync::Arc<dyn autocompare_vfs::Vfs>,
        opts: FolderOptions,
    ) -> JobHandle<FolderComparison> {
        Self::spawn(move |cancel, progress| {
            progress(JobProgress::new(0, None, "Starting folder compare..."));
            let res = crate::vfs_compare::compare_vfs_folders_cancellable(
                &*left,
                &*right,
                &opts,
                Some(&cancel),
            )?;
            progress(JobProgress::new(
                res.entries.len(),
                Some(res.entries.len()),
                "Folder compare complete",
            ));
            Ok(res)
        })
    }

    /// Spawns a background sync planning job.
    pub fn spawn_sync_plan(
        left: impl AsRef<Path>,
        right: impl AsRef<Path>,
        opts: SyncOptions,
    ) -> JobHandle<SyncPlan> {
        Self::spawn_sync_plan_with_compare(left, right, opts, FolderOptions::default())
    }

    /// Spawns a background sync planning job with explicit folder
    /// comparison rules (depth limit, content compare, name
    /// filters): the background plan mirrors the folder view it
    /// was previewed with.
    pub fn spawn_sync_plan_with_compare(
        left: impl AsRef<Path>,
        right: impl AsRef<Path>,
        opts: SyncOptions,
        compare: FolderOptions,
    ) -> JobHandle<SyncPlan> {
        let left = left.as_ref().to_path_buf();
        let right = right.as_ref().to_path_buf();
        Self::spawn(move |cancel, progress| {
            progress(JobProgress::new(0, None, "Planning sync..."));
            let plan =
                plan_sync_with_compare_cancellable(&left, &right, &opts, &compare, Some(&cancel))?;
            progress(JobProgress::new(
                plan.steps.len(),
                Some(plan.steps.len()),
                "Sync planning complete",
            ));
            Ok(plan)
        })
    }

    /// Spawns a background sync apply job.
    pub fn spawn_sync_apply(
        left: impl AsRef<Path>,
        right: impl AsRef<Path>,
        plan: SyncPlan,
    ) -> JobHandle<SyncReport> {
        let left = left.as_ref().to_path_buf();
        let right = right.as_ref().to_path_buf();
        Self::spawn(move |cancel, progress| {
            let total = plan.steps.len();
            progress(JobProgress::new(0, Some(total), "Applying sync..."));
            let prog_cb = {
                let p = Arc::clone(&progress);
                move |done: usize, tot: usize, rel: &str| {
                    p(JobProgress::new(done, Some(tot), format!("Syncing {rel}")));
                }
            };
            let report =
                apply_sync_cancellable(&left, &right, &plan, Some(&cancel), Some(&prog_cb))?;
            progress(JobProgress::new(
                report.copied.saturating_add(report.deleted),
                Some(total),
                "Sync apply complete",
            ));
            Ok(report)
        })
    }

    /// Spawns a background three-way folder merge planning job.
    pub fn spawn_folder_merge_plan(
        base: impl AsRef<Path>,
        left: impl AsRef<Path>,
        right: impl AsRef<Path>,
    ) -> JobHandle<TreeMergePlan> {
        let base = base.as_ref().to_path_buf();
        let left = left.as_ref().to_path_buf();
        let right = right.as_ref().to_path_buf();
        Self::spawn(move |cancel, progress| {
            progress(JobProgress::new(0, None, "Planning folder merge..."));
            let plan = plan_tree_merge_cancellable(&base, &left, &right, Some(&cancel))?;
            progress(JobProgress::new(
                plan.steps.len(),
                Some(plan.steps.len()),
                "Folder merge planning complete",
            ));
            Ok(plan)
        })
    }

    /// Spawns a background three-way folder merge apply job.
    pub fn spawn_folder_merge_apply(
        left: impl AsRef<Path>,
        right: impl AsRef<Path>,
        plan: TreeMergePlan,
        output: impl AsRef<Path>,
    ) -> JobHandle<TreeMergeReport> {
        let left = left.as_ref().to_path_buf();
        let right = right.as_ref().to_path_buf();
        let output = output.as_ref().to_path_buf();
        Self::spawn(move |cancel, progress| {
            let total = plan.steps.len();
            progress(JobProgress::new(0, Some(total), "Applying folder merge..."));
            let prog_cb = {
                let p = Arc::clone(&progress);
                move |done: usize, tot: usize, rel: &str| {
                    p(JobProgress::new(done, Some(tot), format!("Merging {rel}")));
                }
            };
            let report = apply_tree_merge_cancellable(
                &left,
                &right,
                &plan,
                &output,
                Some(&cancel),
                Some(&prog_cb),
            )?;
            progress(JobProgress::new(
                report.written.saturating_add(report.dirs_created),
                Some(total),
                "Folder merge apply complete",
            ));
            Ok(report)
        })
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]
mod tests {
    use super::*;
    use crate::SyncMode;
    use std::time::Duration;

    #[test]
    fn test_cancellation_token_and_status() {
        let token = CancellationToken::new();
        assert!(!token.is_cancelled());

        let t_clone = token.clone();
        let handle = JobRunner::spawn_with_token(token, move |cancel, progress| {
            progress(JobProgress::new(0, Some(10), "working..."));
            for i in 1..=10 {
                if cancel.load(Ordering::Relaxed) {
                    return Err(Error::Cancelled);
                }
                progress(JobProgress::new(i, Some(10), format!("step {i}")));
                thread::sleep(Duration::from_millis(5));
            }
            Ok(42)
        });

        assert!(handle.is_running() || handle.is_completed());
        t_clone.cancel();
        assert!(t_clone.is_cancelled());

        let res = handle.join();
        assert!(matches!(res, Err(Error::Cancelled) | Ok(42)));
    }

    #[test]
    fn test_job_status_success_and_failure() {
        let success_handle = JobRunner::spawn(|_cancel, _progress| Ok("done"));
        let res = success_handle.join().unwrap();
        assert_eq!(res, "done");

        let fail_handle = JobRunner::spawn(|_cancel, _progress| {
            Err(Error::Unsupported {
                path: "test".to_string(),
                what: "intentional failure",
            })
        });
        let res2: Result<()> = fail_handle.join();
        assert!(res2.is_err());
    }

    #[test]
    fn test_progress_queue_polling_helpers() {
        let handle = JobRunner::spawn(|_cancel, progress| {
            progress(JobProgress::new(1, Some(3), "p1"));
            progress(JobProgress::new(2, Some(3), "p2"));
            progress(JobProgress::new(3, Some(3), "p3"));
            Ok(())
        });

        // Drain or poll while handle is active
        assert!(handle.progress_queue_len() <= 64);
        let first = handle.try_recv_progress();
        assert!(first.is_some() || handle.progress_queue_len() <= 64);
        let _ = handle.join();
    }

    // --- round-sync3 edge coverage: cancellable sync progress ---

    fn write_job_file(path: &Path, contents: &str) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create parent dir");
        }
        std::fs::write(path, contents).expect("write fixture");
    }

    fn job_temp_base(name: &str) -> std::path::PathBuf {
        let base = std::env::temp_dir().join(format!(
            "autocompare_job_sync3_{name}_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).expect("create temp base");
        base
    }

    #[test]
    fn test_spawn_sync_run_parity_and_progress() {
        let base = job_temp_base("run");
        let left = base.join("left");
        let right = base.join("right");
        std::fs::create_dir_all(&left).expect("create left");
        std::fs::create_dir_all(&right).expect("create right");
        write_job_file(&left.join("new.txt"), "new\n");
        write_job_file(&left.join("sub/inner.txt"), "inner\n");
        write_job_file(&right.join("extra.txt"), "extra\n");

        let planner = SyncPlanner::new(&left, &right, SyncMode::Mirror);
        let expected = planner.dry_run().expect("dry run");
        let expected_steps = expected.steps.len();
        assert_ne!(expected_steps, 0, "mirror fixture plans steps");
        assert!(!right.join("new.txt").exists(), "dry run copies nothing");
        assert!(right.join("extra.txt").exists(), "dry run prunes nothing");

        let handle = JobRunner::spawn_sync_run(planner);
        thread::sleep(Duration::from_millis(100));
        assert!(handle.progress_queue_len() <= 64, "progress stays bounded");
        let history = handle.progress_history();
        assert!(!history.is_empty(), "progress visible before join");
        assert!(
            history.iter().any(|p| p.total == Some(expected_steps)),
            "progress totals match the plan: {history:?}"
        );
        let report = handle.join().expect("sync run");
        assert!(report.failed.is_empty());
        assert_eq!(
            report.copied.saturating_add(report.deleted),
            expected_steps,
            "apply parity: report totals match dry-run steps"
        );
        assert!(right.join("new.txt").exists());
        assert!(right.join("sub/inner.txt").exists());
        assert!(!right.join("extra.txt").exists());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn test_spawn_sync_apply_progress_sequence() {
        let base = job_temp_base("apply");
        let left = base.join("left");
        let right = base.join("right");
        std::fs::create_dir_all(&left).expect("create left");
        std::fs::create_dir_all(&right).expect("create right");
        write_job_file(&left.join("a.txt"), "a\n");
        write_job_file(&left.join("b.txt"), "b\n");

        let planner = SyncPlanner::new(&left, &right, SyncMode::UpdateRight);
        let plan = planner.dry_run().expect("dry run");
        let total = plan.steps.len();
        assert_eq!(total, 2);

        let handle = JobRunner::spawn_sync_apply(&left, &right, plan);
        thread::sleep(Duration::from_millis(100));
        let history = handle.progress_history();
        assert!(!history.is_empty(), "apply emits progress");
        assert!(
            history.iter().any(|p| p.message.contains("a.txt")),
            "per-file progress names the file: {history:?}"
        );
        assert!(
            history
                .iter()
                .any(|p| p.message.contains("Sync apply complete")),
            "final progress closes the run: {history:?}"
        );
        assert!(
            history.iter().all(|p| p.total.is_none_or(|t| t == total)),
            "every total matches the step count: {history:?}"
        );
        let report = handle.join().expect("apply");
        assert_eq!(report.copied, total);
        assert!(report.failed.is_empty());
        assert!(right.join("a.txt").exists());
        assert!(right.join("b.txt").exists());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn test_precancelled_token_job_reports_cancelled_status() {
        let token = CancellationToken::new();
        token.cancel();
        assert!(token.is_cancelled());
        let handle = JobRunner::spawn_with_token(token, |cancel, _progress| {
            if cancel.load(Ordering::Relaxed) {
                return Err(Error::Cancelled);
            }
            Ok(1)
        });
        thread::sleep(Duration::from_millis(50));
        assert_eq!(handle.status(), JobStatus::Cancelled);
        let err = handle.join().unwrap_err();
        assert!(matches!(err, Error::Cancelled));
    }
}
