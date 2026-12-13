# Design: fsevents-live-directory-watch

## Context

See `proposal.md` for motivation and scope. Currently:
- `AppState::start_initial_loads` (`src/app.rs`, invoked from `App::on_ready` in `src/main.rs`) triggers the initial off-thread loads for both panes, and `navigate_pane_with_history` updates `pane.cwd` on every directory navigation.
- `AppState::refresh_pane_with_options` already performs flicker-free in-place off-thread directory reloads that preserve cursor proximity, scroll position, active quick filter, and multi-selection, and `finish_pane_refresh_with_options` synchronizes any open Quick Look preview.
- Inline editing states (`path_jump`, `rename`, `new_folder`) and transfer states (`active_op`, `pending_conflict`) live directly on `AppState`.
- `Cargo.toml` enforces `unsafe_code = "forbid"` (`#![forbid(unsafe_code)]` in `src/main.rs`).

Constraints: macOS-only, `#![forbid(unsafe_code)]`, minimal dependencies, zero polling loops or idle timers, and `at-rest frames 0` when settled.

## Goals / Non-Goals

**Goals:**
- Keep both panes and any open Quick Look preview fresh automatically when external macOS apps create, modify, rename, or remove direct children of either pane's open directory.
- Keep idle CPU at 0% (kernel-pushed Apple FSEvents + fully blocking coalescer thread) and avoid redundant reloads during rapid bursts or deep-subtree build activity.
- Protect active inline edits (`F2`, `⇧⌘N`/`F7`, `⇧⌘G`/`⌘L`) and in-flight transfers (`active_op`, `pending_conflict`) from disruptive refreshes via clean deferral.
- Keep headless scenes/snapshots (`--snap`, `--tree`, `--script`, `--scene`) completely watcher-free and tear down the FSEvents stream cleanly on window close/quit.

**Non-Goals:**
- Recursive directory watching or live folder-size recalculation across deep subtrees.
- Cross-platform abstraction for Linux `inotify` or Windows `ReadDirectoryChangesW` (zeropane is strictly macOS-only).
- Replacing or disabling manual `⌘R` / `⇧⌘R` refresh.

## Decisions

### 1. Minimal macOS FSEvents dependency (`notify` with `default-features = false, features = ["macos_fsevent"]`)
- **Choice**: Add `notify = { version = "8", default-features = false, features = ["macos_fsevent"] }` to `Cargo.toml` and use `notify::FsEventWatcher` directly inside `src/watcher.rs`.
- **Rationale**:
  - Directly targets Apple's native CoreServices FSEvents API (`FSEventStreamCreate` + dispatch queue) with zero polling.
  - Disabling default features omits `crossbeam-channel` and non-macOS backends, keeping dependencies lean.
  - Keeps `unsafe_code = "forbid"` intact in zeropane rather than hand-writing raw CoreFoundation/FSEvents C FFI.
- **Alternatives considered**:
  - Hand-rolling `FSEventStreamCreate` FFI would require relaxing `#![forbid(unsafe_code)]` and maintaining delicate CoreFoundation retain/release & callback lifetime invariants.
  - Periodic polling (`PollWatcher` or `std::thread::sleep` loop) violates zeropane's zero-idle-CPU standard.

### 2. Strict immediate-child & non-Access event filtering (`src/watcher.rs`)
- **Choice**: Keep a shared `Arc<Mutex<WatchedTargets>>` holding the current canonicalized + raw paths for `(Option<PathBuf>, Option<PathBuf>)` (left and right panes). Inside the FSEvents callback:
  - Ignore `EventKind::Access(_)` completely (read-only accesses never change directory listings or file contents).
  - For any event with `paths`, check each path against each watched pane directory using `is_direct_or_self_change(event_path, watched_dir)`:
    - Matches iff `same_path(event_path, watched_dir)` OR `event_path.parent().is_some_and(|p| same_path(p, watched_dir))`.
  - If `event.paths.is_empty()` (e.g., an FSEvents `Rescan` / `RootChanged` flag with no specific paths), mark both watched panes dirty so external root-level events still recover cleanly.
- **Rationale**: On macOS, FSEvents delivers subtree notifications at the kernel level (and `notify`'s `NonRecursive` filter may still pass certain directory/rescan notifications). Explicitly checking immediate-child or self equality guarantees zero refreshes from deep build directories like `target/debug/...` or `.git/objects/...`, while still catching file creation, modification, rename, deletion, and removal of the watched folder itself.

### 3. Zero-idle-CPU event-driven coalescing thread (`COALESCE_WINDOW = 150 ms`)
- **Choice**: Spawn one named background thread (`"zeropane-fsevents"`) connected to an `mpsc::channel::<WatchCommand>()` where `WatchCommand` is either `Dirty { left: bool, right: bool }` or `Shutdown`.
  - Idle state: blocks indefinitely on `rx.recv()` — **0 wakeups, 0 timers, 0% CPU**.
  - Burst state: on receiving `Dirty { left, right }`, starts a `150 ms` deadline (`Instant::now() + COALESCE_WINDOW`) and drains subsequent messages with `rx.recv_timeout(remaining)` until the deadline expires (or `Shutdown` arrives), OR-ing `left |= d.left; right |= d.right`.
  - Delivery: invokes a single callback (`Arc<dyn Fn(bool, bool) + Send + Sync>`) — in production, `handle.update_if(move |state, tx| state.handle_fs_watch_event(left, right, tx))` — and returns immediately to blocking `rx.recv()`.
- **Rationale**: Coalesces bursts like `git checkout`, `tar -xzf`, or multi-file saves into a single off-thread directory scan while costing literally zero CPU cycles when idle. Using a callback abstraction also lets unit tests assert real macOS FSEvents delivery and coalescing deterministically without needing a live GUI window.

### 4. Reconciling watched directories with deduplication
- **Choice**: `DirWatcher::set_panes(left_dir: &Path, right_dir: &Path)` compares the deduplicated set of desired watched directories (1 or 2 paths) against currently registered `watched_paths: Vec<PathBuf>`:
  - Unwatch any path no longer displayed by either pane (ignoring benign errors if the path was already removed).
  - Watch any newly entered path via `watcher.watch(path, RecursiveMode::NonRecursive)` (silently skipping unreadable/missing paths without failing navigation).
  - Update `WatchedTargets` (storing both raw and best-effort canonicalized paths so macOS `/var` ↔ `/private/var` and `/tmp` ↔ `/private/tmp` symlinks match FSEvents' canonical paths reliably!).
- **macOS `/private` symlink detail**: FSEvents ALWAYS reports canonical `/private/var/...` and `/private/tmp/...` paths even when a pane is opened at `/var/...` or `/tmp/...`. Storing `canonical: Option<PathBuf>` alongside `raw: PathBuf` inside `WatchedTargets` ensures immediate-child matching works reliably for `/tmp`, `/var`, and symlinked directories!

### 5. Quiet refresh & safe deferral in `src/app.rs`
- **Choice**:
  - Add `dir_watcher: Option<DirWatcher>` and `deferred_watch_refresh: [bool; 2]` (`[left, right]`) on `AppState`.
  - Start `DirWatcher` lazily inside `start_initial_loads()` (only when `self.app_handle.is_some()`), so headless scenes/snapshots and `Runtime` UI tests never spawn OS watchers.
  - Call `self.sync_directory_watcher()` inside `start_initial_loads()` and `navigate_pane_with_history(...)`.
  - Call `self.stop_directory_watcher()` in `App::on_close` and `App::on_quit`.
  - Implement `handle_fs_watch_event(&mut self, left_dirty: bool, right_dirty: bool, tx: &mut Tx) -> bool`:
    - If `self.active_op.is_some() || self.pending_conflict.is_some()`: suppress (internal operation owns refresh on completion) and return `false`.
    - For each dirty pane `side`:
      - If `self.is_inline_editing_blocking_refresh(side)` (`self.path_jump.is_some()` OR `self.rename.as_ref().is_some_and(|r| r.side == side)` OR `self.new_folder.as_ref().is_some_and(|nf| nf.side == side)`): set `self.deferred_watch_refresh[side_idx] = true` and skip immediate refresh!
      - Otherwise: clear `deferred_watch_refresh[side_idx]` and trigger quiet in-place refresh (`refresh_pane_with_options(side, current_selected_non_parent_name, side == self.active, tx)`) WITHOUT touching `self.status_notice`, `self.bookmarks_popover`, or `self.type_ahead`!
    - Return `false` synchronously (the actual redraw happens only when the off-thread directory read finishes and delivers its result via `finish_pane_refresh_with_options`!).
  - Implement `flush_deferred_watch_refresh(&mut self, tx: &mut Tx)` called right after inline rename, new-folder, or path-jump cancels or finishes, immediately refreshing any pane that received external changes while the user was editing.

## Risks / Trade-offs

- **Risk**: macOS FSEvents reports `/private/tmp/...` when pane `cwd` is `/tmp/...`, causing naive `Path::parent() == cwd` comparison to miss events → **Mitigation**: Precompute `std::fs::canonicalize(dir).ok()` inside `WatchedTargets` whenever watched panes change, and compare event paths against both raw and canonicalized watched directories with zero per-event syscalls.
- **Risk**: Watching a directory that does not exist or has restricted permissions could return an error from `FsEventWatcher::watch` → **Mitigation**: Treat watch registration errors as non-fatal per-path (log-free graceful fallback; manual `⌘R` still works and navigating to a readable folder resumes watching automatically).
- **Risk**: `AppState` currently relies on `Drop` or explicit shutdown to release OS threads → **Mitigation**: Implement `Drop` on `DirWatcher` to drop the `FsEventWatcher`, send `WatchCommand::Shutdown`, and join the coalescer thread cleanly, PLUS call `state.stop_directory_watcher()` in `App::on_close` and `App::on_quit`.
