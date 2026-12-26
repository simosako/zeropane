//! Event-driven macOS FSEvents directory watching for zeropane's two open panes.
//!
//! Watches strictly the left and right pane directories (deduplicated, non-recursive) via
//! Apple's native FSEvents backend with zero polling loops, zero idle timers, and strict
//! immediate-child filtering plus 150 ms burst coalescing.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use notify::{Config, Event, EventKind, FsEventWatcher, RecursiveMode, Watcher};

/// Burst coalescing window applied once an FSEvents notification arrives.
const COALESCE_WINDOW: Duration = Duration::from_millis(150);

#[derive(Clone, Debug, PartialEq, Eq)]
struct WatchedDir {
    raw: PathBuf,
    canonical: Option<PathBuf>,
}

impl WatchedDir {
    fn new(path: &Path, canonical: Option<&Path>) -> Self {
        Self {
            raw: path.to_path_buf(),
            canonical: canonical
                .map(Path::to_path_buf)
                .or_else(|| fs::canonicalize(path).ok()),
        }
    }

    fn watch_key(&self) -> &Path {
        self.canonical.as_deref().unwrap_or(&self.raw)
    }

    fn matches_exact(&self, candidate: &Path) -> bool {
        candidate == self.raw
            || self
                .canonical
                .as_deref()
                .is_some_and(|canon| candidate == canon)
    }

    fn same_dir(&self, other: &Self) -> bool {
        self.matches_exact(&other.raw)
            || other.matches_exact(&self.raw)
            || matches!(
                (self.canonical.as_deref(), other.canonical.as_deref()),
                (Some(a), Some(b)) if a == b
            )
    }

    fn is_direct_or_self_change(&self, event_path: &Path) -> bool {
        if self.matches_exact(event_path) {
            return true;
        }
        event_path
            .parent()
            .is_some_and(|parent| self.matches_exact(parent))
    }
}

#[derive(Default)]
struct WatchedTargets {
    left: Option<WatchedDir>,
    right: Option<WatchedDir>,
}

enum WatchCommand {
    Dirty { left: bool, right: bool },
    Shutdown,
}

/// Manages macOS FSEvents subscriptions for the two open panes and coalesces rapid bursts
/// on an idle-blocking worker thread.
pub struct DirWatcher {
    watcher: Option<FsEventWatcher>,
    watched_paths: Vec<PathBuf>,
    targets: Arc<Mutex<WatchedTargets>>,
    tx: Option<mpsc::Sender<WatchCommand>>,
    coalescer: Option<JoinHandle<()>>,
}

impl DirWatcher {
    /// Creates an idle macOS FSEvents watcher that invokes `on_dirty(left_dirty, right_dirty)`
    /// after coalescing bursts of relevant changes.
    pub fn new(on_dirty: impl Fn(bool, bool) + Send + Sync + 'static) -> notify::Result<Self> {
        Self::with_coalesce_window(COALESCE_WINDOW, on_dirty)
    }

    fn with_coalesce_window(
        coalesce_window: Duration,
        on_dirty: impl Fn(bool, bool) + Send + Sync + 'static,
    ) -> notify::Result<Self> {
        let targets = Arc::new(Mutex::new(WatchedTargets::default()));
        let (tx, rx) = mpsc::channel::<WatchCommand>();

        let coalescer =
            spawn_coalescer(rx, coalesce_window, Arc::new(on_dirty)).map_err(notify::Error::io)?;

        let cb_targets = Arc::clone(&targets);
        let cb_tx = tx.clone();
        let watcher = FsEventWatcher::new(
            move |res: notify::Result<Event>| {
                let Ok(event) = res else {
                    return;
                };
                let (left_dirty, right_dirty) = {
                    let Ok(guard) = cb_targets.lock() else {
                        return;
                    };
                    classify_event(&event, &guard)
                };
                if left_dirty || right_dirty {
                    let _ = cb_tx.send(WatchCommand::Dirty {
                        left: left_dirty,
                        right: right_dirty,
                    });
                }
            },
            Config::default(),
        )?;

        Ok(Self {
            watcher: Some(watcher),
            watched_paths: Vec::new(),
            targets,
            tx: Some(tx),
            coalescer: Some(coalescer),
        })
    }

    /// Reconciles the watched macOS FSEvents directories to match `left_dir` and `right_dir`,
    /// reusing precomputed canonical paths when available to avoid redundant `canonicalize` calls.
    ///
    /// Deduplicates when both panes view the same directory (including symlink aliases), skips
    /// remote/non-local panes (`None`), and ignores unreadable/missing paths gracefully.
    pub fn set_panes_with_canonical(
        &mut self,
        left_dir: Option<&Path>,
        left_canonical: Option<&Path>,
        right_dir: Option<&Path>,
        right_canonical: Option<&Path>,
    ) {
        let left_target = left_dir.map(|dir| WatchedDir::new(dir, left_canonical));
        let right_target = right_dir.map(|dir| WatchedDir::new(dir, right_canonical));

        let mut desired: Vec<PathBuf> = Vec::with_capacity(2);
        let mut left_exists = false;
        if let Some(left) = &left_target {
            let left_key = left.watch_key().to_path_buf();
            if left_key.is_dir() {
                left_exists = true;
                desired.push(left_key);
            }
        }
        if let Some(right) = &right_target {
            let right_key = right.watch_key().to_path_buf();
            let same_as_left = left_exists
                && left_target
                    .as_ref()
                    .is_some_and(|left| left.same_dir(right));
            if right_key.is_dir() && !same_as_left {
                desired.push(right_key);
            }
        }

        if let Ok(mut guard) = self.targets.lock() {
            guard.left = left_target;
            guard.right = right_target;
        }

        let Some(watcher) = self.watcher.as_mut() else {
            return;
        };

        // Unwatch any canonical paths no longer needed by either pane.
        let mut retained = Vec::with_capacity(desired.len());
        for existing in self.watched_paths.drain(..) {
            if desired.iter().any(|d| d == &existing) {
                retained.push(existing);
            } else {
                let _ = watcher.unwatch(&existing);
            }
        }

        // Watch newly entered canonical directories (non-recursive).
        for path in desired {
            if retained.iter().any(|p| p == &path) {
                continue;
            }
            if watcher.watch(&path, RecursiveMode::NonRecursive).is_ok() {
                retained.push(path);
            }
        }

        self.watched_paths = retained;
    }

    #[cfg(test)]
    pub fn set_panes(&mut self, left_dir: &Path, right_dir: &Path) {
        self.set_panes_with_canonical(Some(left_dir), None, Some(right_dir), None);
    }

    /// Stops the macOS FSEvents stream and shuts down the coalescer worker thread cleanly.
    pub fn stop(&mut self) {
        // Drop the FSEvents stream first so no further callbacks fire.
        self.watcher = None;
        self.watched_paths.clear();
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(WatchCommand::Shutdown);
        }
        if let Some(handle) = self.coalescer.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for DirWatcher {
    fn drop(&mut self) {
        self.stop();
    }
}

fn spawn_coalescer(
    rx: mpsc::Receiver<WatchCommand>,
    window: Duration,
    on_dirty: Arc<dyn Fn(bool, bool) + Send + Sync>,
) -> io::Result<JoinHandle<()>> {
    let builder = thread::Builder::new().name("zeropane-fsevents".to_owned());
    let worker = move || {
        // Block completely when idle (0% CPU, zero periodic timers).
        while let Ok(cmd) = rx.recv() {
            let (mut left_dirty, mut right_dirty) = match cmd {
                WatchCommand::Dirty { left, right } => (left, right),
                WatchCommand::Shutdown => break,
            };

            let deadline = Instant::now() + window;
            let mut shutting_down = false;
            while let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
                match rx.recv_timeout(remaining) {
                    Ok(WatchCommand::Dirty { left, right }) => {
                        left_dirty |= left;
                        right_dirty |= right;
                    }
                    Ok(WatchCommand::Shutdown) | Err(RecvTimeoutError::Disconnected) => {
                        shutting_down = true;
                        break;
                    }
                    Err(RecvTimeoutError::Timeout) => break,
                }
            }

            if shutting_down {
                break;
            }
            if left_dirty || right_dirty {
                on_dirty(left_dirty, right_dirty);
            }
        }
    };

    builder.spawn(worker)
}

fn classify_event(event: &Event, targets: &WatchedTargets) -> (bool, bool) {
    // Ignore read-only access events so Spotlight / Finder metadata reads never cause redraws.
    if matches!(event.kind, EventKind::Access(_)) {
        return (false, false);
    }

    if event.paths.is_empty() {
        // Root-level rescan flags with no paths refresh watched panes conservatively.
        return (targets.left.is_some(), targets.right.is_some());
    }

    let mut left_dirty = false;
    let mut right_dirty = false;
    for path in &event.paths {
        if !left_dirty
            && targets
                .left
                .as_ref()
                .is_some_and(|dir| dir.is_direct_or_self_change(path))
        {
            left_dirty = true;
        }
        if !right_dirty
            && targets
                .right
                .as_ref()
                .is_some_and(|dir| dir.is_direct_or_self_change(path))
        {
            right_dirty = true;
        }
        if left_dirty && right_dirty {
            break;
        }
    }

    (left_dirty, right_dirty)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TestDir;
    use notify::event::{AccessKind, CreateKind, ModifyKind, RemoveKind};
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn classify_event_matches_direct_children_and_self_while_ignoring_deep_nested_and_access() {
        let left_raw = PathBuf::from("/tmp/zeropane-left");
        let right_raw = PathBuf::from("/tmp/zeropane-right");
        let targets = WatchedTargets {
            left: Some(WatchedDir {
                raw: left_raw,
                canonical: Some(PathBuf::from("/private/tmp/zeropane-left")),
            }),
            right: Some(WatchedDir {
                raw: right_raw.clone(),
                canonical: Some(PathBuf::from("/private/tmp/zeropane-right")),
            }),
        };

        // Direct child via macOS canonical `/private/tmp/...` matches Left only.
        let ev_direct = Event::new(EventKind::Create(CreateKind::File))
            .add_path(PathBuf::from("/private/tmp/zeropane-left/hello.txt"));
        assert_eq!(classify_event(&ev_direct, &targets), (true, false));

        // Watched directory itself (e.g. removed or metadata changed) matches Right only.
        let ev_self = Event::new(EventKind::Remove(RemoveKind::Folder)).add_path(right_raw);
        assert_eq!(classify_event(&ev_self, &targets), (false, true));

        // Deeply nested build output (`target/debug/foo.o`) is strictly ignored.
        let ev_deep = Event::new(EventKind::Modify(ModifyKind::Any)).add_path(PathBuf::from(
            "/private/tmp/zeropane-left/target/debug/foo.o",
        ));
        assert_eq!(classify_event(&ev_deep, &targets), (false, false));

        // Pure read Access event on direct child is strictly ignored.
        let ev_access = Event::new(EventKind::Access(AccessKind::Any))
            .add_path(PathBuf::from("/private/tmp/zeropane-left/hello.txt"));
        assert_eq!(classify_event(&ev_access, &targets), (false, false));

        // Unrelated directory is ignored.
        let ev_other = Event::new(EventKind::Create(CreateKind::File))
            .add_path(PathBuf::from("/private/tmp/somewhere-else/file.txt"));
        assert_eq!(classify_event(&ev_other, &targets), (false, false));
    }

    #[test]
    fn coalescer_folds_burst_events_into_single_callback() {
        let (tx, rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_clone = Arc::clone(&calls);

        let handle = spawn_coalescer(
            rx,
            Duration::from_millis(100),
            Arc::new(move |left, right| {
                calls_clone.fetch_add(1, Ordering::SeqCst);
                let _ = done_tx.send((left, right));
            }),
        )
        .expect("spawn coalescer");

        // Fire 20 rapid events across Left and Right within a few milliseconds.
        for i in 0..20 {
            tx.send(WatchCommand::Dirty {
                left: i % 2 == 0,
                right: i % 2 == 1,
            })
            .expect("send dirty");
        }

        let result = done_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("coalesced callback");
        assert_eq!(result, (true, true));
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        tx.send(WatchCommand::Shutdown).expect("shutdown");
        handle.join().expect("join coalescer");
    }

    #[test]
    fn macos_fsevents_watcher_delivers_external_file_creation_and_stops_cleanly() {
        let ws = crate::test_support::TestWorkspace::new("watch-live");
        let left_dir = &ws.left;
        let right_dir = &ws.right;

        let (notify_tx, notify_rx) = mpsc::channel();
        let mut watcher =
            DirWatcher::with_coalesce_window(Duration::from_millis(50), move |left, right| {
                let _ = notify_tx.send((left, right));
            })
            .expect("create macOS FSEvents watcher");
        watcher.set_panes(left_dir, right_dir);

        // Give macOS FSEvents stream a brief moment to settle initial registration.
        thread::sleep(Duration::from_millis(80));
        while notify_rx.try_recv().is_ok() {}

        // Creating a direct child in left_dir must deliver a Left dirty notification.
        // Do not assert `!right` here: macOS `fseventsd` delivers directory creation / rescan
        // events asynchronously (and coalesced across the 50 ms window), so delayed events for
        // `right_dir` from `TestWorkspace::new` can arrive after the brief settle sleep on loaded
        // CI runners. Strict left/right isolation is verified deterministically in
        // `classify_event_matches_direct_children_and_self_while_ignoring_deep_nested_and_access`.
        fs::write(left_dir.join("external.txt"), "hello").expect("write external file");
        let mut saw_left = false;
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if let Ok((left, _right)) = notify_rx.recv_timeout(Duration::from_millis(200))
                && left
            {
                saw_left = true;
                break;
            }
        }
        assert!(
            saw_left,
            "expected macOS FSEvents notification for direct child write"
        );

        // Clean shutdown must not hang.
        watcher.stop();
    }

    #[test]
    fn set_panes_deduplicates_symlinked_aliases_of_the_same_directory() {
        let root = TestDir::new("watch-symlink-dedup");
        let real_dir = root.join("real");
        let alias_dir = root.join("alias");
        fs::create_dir_all(&real_dir).expect("create real dir");
        std::os::unix::fs::symlink(&real_dir, &alias_dir).expect("create symlink alias");

        let mut watcher = DirWatcher::with_coalesce_window(Duration::from_millis(50), |_, _| {})
            .expect("create watcher");
        watcher.set_panes(&alias_dir, &real_dir);
        assert_eq!(
            watcher.watched_paths.len(),
            1,
            "symlink alias and canonical directory must be deduplicated to one watch path"
        );

        watcher.stop();
    }
}
