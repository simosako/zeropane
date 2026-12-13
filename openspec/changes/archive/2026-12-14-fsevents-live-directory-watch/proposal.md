# Proposal: fsevents-live-directory-watch

## Why

Users frequently edit, download, build, rename, or remove files outside zeropane (e.g. from Terminal, browsers, IDEs, or Finder) while keeping zeropane open side by side. Currently, panes only reflect external filesystem changes after pressing `⌘R` / `⇧⌘R` or re-navigating. Adding macOS-native FSEvents directory watching for only the two currently open pane directories keeps both panes and any open Quick Look preview automatically fresh with zero polling loops and near-zero idle CPU/GPU usage.

## What Changes

- **Event-driven macOS FSEvents watcher (`src/watcher.rs`)**:
  - Add minimal macOS-only FSEvents support via `notify = { version = "8", default-features = false, features = ["macos_fsevent"] }`, preserving `#![forbid(unsafe_code)]` across zeropane.
  - Watch strictly the two currently open pane directories (deduplicated when both panes display the same path) with `RecursiveMode::NonRecursive` plus strict path filtering so only changes to direct children or the watched directory itself trigger refreshes (ignoring noisy deep-subtree writes such as `target/` or `node_modules/` and ignoring pure `Access` read events).
  - Coalesce burst events on a dedicated event-driven worker thread that blocks completely (`mpsc::Receiver::recv`) when idle (0% CPU, zero periodic timers) and folds rapid bursts arriving within a short ~150 ms window into a single pane refresh update.
- **Quiet, non-disruptive automatic pane refresh & Quick Look sync (`src/app.rs`)**:
  - Automatically trigger quiet in-place off-thread refreshes for affected pane(s) while preserving cursor proximity, scroll offset, active quick filter, multi-selection, and existing status notices (never overwriting transient user status messages).
  - Reload an open Quick Look preview when the active pane's directory receives external changes so edits to the currently previewed file appear automatically.
  - Defer/suppress disruptive automatic refreshes while inline rename (`F2`), inline new folder (`⇧⌘N` / `F7`), inline path jump (`⇧⌘G` / `⌘L`), active internal file transfers (`active_op`), or conflict prompts (`pending_conflict`) are open, and flush any deferred refresh once the inline editing finishes or cancels.
- **Clean lifecycle & manual fallback (`src/main.rs`, `README.md`)**:
  - Start watching only after frame 1 (`start_initial_loads` in `App::on_ready`), keep headless scenes/snapshots completely watcher-free, and stop the FSEvents stream and coalescer thread cleanly in `App::on_close` / `App::on_quit`.
  - Keep `⌘R` and `⇧⌘R` manual refresh fully available at all times.

## Capabilities

### New Capabilities
- *(none — extends existing `directory-browsing` spec)*

### Modified Capabilities
- `directory-browsing`: Add event-driven macOS FSEvents automatic directory watching for both open panes with non-recursive immediate-child filtering, burst coalescing, safe deferral during inline editing, Quick Look synchronization, and clean shutdown.

## Impact

- **Dependencies**: Adds `notify = { version = "8", default-features = false, features = ["macos_fsevent"] }` to `Cargo.toml` (leanest native Apple FSEvents configuration; zero `unsafe` in zeropane).
- **Modules**:
  - New `src/watcher.rs`: `DirWatcher`, `WatchUpdate`, immediate-child / non-`Access` event filtering, blocking coalescer thread, dynamic watch-path reconciliation, and macOS integration/unit tests.
  - `src/app.rs`: `dir_watcher`, `deferred_watch_refresh`, watcher sync on initial load & pane navigation, `handle_fs_watch_event`, quiet in-place refresh, deferred refresh flush after inline edit completion/cancellation, and clean `stop_directory_watcher`.
  - `src/main.rs`: register `mod watcher;` and invoke `state.stop_directory_watcher()` in `on_close` / `on_quit`.
  - `README.md`: document live macOS FSEvents auto-refresh alongside manual `⌘R` / `⇧⌘R`.
- **Performance**: Zero polling loops, zero idle timers, zero idle CPU wakeups when no filesystem events occur, and `at-rest frames 0` when idle.
