# Tasks

## 1. Shared Native Menu & Dock Bookmarks Builder

- [x] 1.1 Extract a shared native menu builder (in `src/menu.rs` or `src/main.rs`) that constructs all custom menu bar items (`About zeropane`, `File` with `New Window` `⌘N` and `New Folder` `⇧⌘N`, `View`, and `Go`) together with `.dock()` items for existing macOS Quick Access folders (`Home`, `Desktop`, `Documents`, `Downloads`, `Applications`, `Volumes`), an optional separator, and user-registered bookmarks with unique IDs (`dock-qa-*`, `dock-bookmark-*`) and duplicate-title disambiguation via home-abbreviated paths; verify with unit tests covering empty bookmarks, populated bookmarks, duplicate basenames, and menu shortcut metadata (`cargo test`).
- [x] 1.2 Wire startup menu registration in `src/main.rs` to use the shared builder with persisted user bookmarks and add `AppState::sync_native_menus` called after `toggle_bookmark_active` and `remove_bookmark_at` so Dock menu entries stay synchronized at runtime without affecting headless/unit runs where `app_handle` is `None`; verify with `cargo test`.

## 2. Dock Bookmark Navigation & Standby Window Lifecycle

- [x] 2.1 Implement `AppState::open_dock_bookmark` in `src/app.rs` to reopen/activate the window via `AppHandle::open`, restart FSEvents watching and quietly refresh the right pane if reopening from closed standby, dismiss transient overlays/editors and any left-pane Quick Look preview, activate `PaneSide::Left`, and navigate the left pane to the chosen directory while preserving the right pane and safely deferring navigation during an active transfer or conflict prompt (and reporting missing folders cleanly); verify with unit tests covering normal navigation, right-pane preservation, left-pane preview dismissal, busy/conflict guard, and missing directory handling (`cargo test`).
- [x] 2.2 Enable macOS window-closed standby in `src/main.rs` (`App::keep_running().release_gpu_when_closed()`) with `window_closed` tracking on `AppState`, `on_close` stopping FSEvents and flushing persisted state, `on_reopen` and `File -> New Window` (`⌘N`) restarting FSEvents and quietly refreshing both panes when reopening from standby, and `on_quit` cleaning up watchers and persisting state; verify standby close/reopen state transitions with unit tests (`cargo test`).

## 3. Documentation & End-to-End Verification

- [x] 3.1 Update `README.md` to document the Dock right-click bookmarks menu and `⌘N` (`New Window`) shortcut concisely; verify markdown formatting and consistency with the implemented menu structure.
- [x] 3.2 Run full quality gates (`cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`), verify headless Rune scenes (`cargo run -- --tree --scene default` and `--scene bookmarks-popover`) render cleanly with zero idle redraws, and refresh the local CodeGraph index (`codegraph sync`).
