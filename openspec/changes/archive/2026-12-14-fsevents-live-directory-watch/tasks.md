# Tasks: fsevents-live-directory-watch

## 1. Dependency & macOS FSEvents Watcher (`Cargo.toml`, `src/watcher.rs`)
- [x] 1.1 Add `notify = { version = "8", default-features = false, features = ["macos_fsevent"] }` to `Cargo.toml` (keeping `unsafe_code = "forbid"` intact).
- [x] 1.2 Create `src/watcher.rs` implementing `DirWatcher` using `notify::FsEventWatcher` (`RecursiveMode::NonRecursive`), deduplicated left/right watched directories with cached canonical paths (handling macOS `/tmp` ↔ `/private/tmp` symlinks), strict immediate-child + self + non-`Access` event filtering, an idle-blocking (`recv()`) 150 ms burst-coalescing worker thread, and clean `Drop` shutdown.
- [x] 1.3 Add unit & macOS integration tests in `src/watcher.rs` verifying immediate-child filtering, deep-subtree and `Access` event suppression, `/private` canonical path matching, burst coalescing, dynamic pane directory switching, and real macOS FSEvents delivery on a temporary directory.

## 2. Quiet Auto-Refresh, Deferral, and Quick Look Sync (`src/app.rs`)
- [x] 2.1 Add `dir_watcher: Option<DirWatcher>` and `deferred_watch_refresh: [bool; 2]` to `AppState`, starting the watcher in `start_initial_loads` (only when `app_handle.is_some()`), synchronizing watched paths in `navigate_pane_with_history`, and exposing `stop_directory_watcher`.
- [x] 2.2 Implement `handle_fs_watch_event` for quiet in-place off-thread refresh (preserving cursor proximity, scroll, quick filter, multi-selection, and `status_notice`, and reloading open Quick Look when active pane changes), suppressing refreshes during `active_op`/`pending_conflict` and deferring during active `rename`/`new_folder`/`path_jump`.
- [x] 2.3 Implement `flush_deferred_watch_refresh` and call it whenever `rename`, `new_folder`, or `path_jump` finishes or cancels.
- [x] 2.4 Add unit tests in `src/app.rs` verifying quiet auto-refresh preserves `status_notice`, filter, and selection; reloads open Quick Look on external modification; defers during inline rename/new-folder/path-jump and flushes on cancel; suppresses during `pending_conflict`/`active_op`; and preserves manual `⌘R` / `⇧⌘R`.

## 3. Lifecycle Integration & Docs (`src/main.rs`, `README.md`)
- [x] 3.1 Declare `mod watcher;` in `src/main.rs` and call `state.stop_directory_watcher()` inside `on_close` and `on_quit` alongside `flush_persisted_state()`.
- [x] 3.2 Update `README.md` to document event-driven macOS FSEvents live directory refresh alongside manual `⌘R` / `⇧⌘R`.

## 4. Verification
- [x] 4.1 Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `rune check`, headless snapshot verification (`--scene default`, confirming `at-rest frames 0` and zero watchers spawned), and `codegraph sync`.
