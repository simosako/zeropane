# Tasks: bookmarks-popover-and-state-persistence

## 1. Lightweight Atomic State Persistence (`src/state_store.rs`)
- [x] 1.1 Create `src/state_store.rs` (`#![forbid(unsafe_code)]`, pure `std`) defining `PersistedState` (`show_hidden`, `left_dir`, `right_dir`, `left_sort`, `right_sort`, `window_size`, `bookmarks`), `default_state_path(home_dir)`, escaping/unescaping for line-based `version=1` format, `load_from_path`, and atomic `save_to_path` (temp sibling file + rename).
- [x] 1.2 Add unit tests in `src/state_store.rs` covering round-trip serialization (including Unicode/Japanese paths, spaces, backslashes, and newlines), bookmark deduplication and 64-item cap, window-size clamping, graceful recovery from missing or partially corrupted files, and atomic overwrite without leaving temp files behind.

## 2. Bookmarks, Quick Access, Popover State, and Persistence Wiring (`src/app.rs`)
- [x] 2.1 Add `QuickAccessKind`, `QuickAccessItem`, and `BookmarksPopoverState` to `src/app.rs`, plus `bookmarks`, `bookmarks_popover`, `window_size`, `persistence_path`, and `last_saved_state` fields on `AppState` with a `AppState::from_persisted(...)` constructor that restores valid saved directories (falling back cleanly to default start dir when missing), sort specs, `show_hidden`, and bookmarks.
- [x] 2.2 Implement `toggle_bookmarks_popover`, `open_bookmarks_popover`, `close_bookmarks_popover`, `toggle_bookmark_active`, `remove_bookmark_at`, `jump_quick_access`, `activate_popover_index`, `record_window_geometry`, and `flush_persisted_state` (skipping redundant writes when snapshot is unchanged, persisting immediately on bookmark/hidden/sort changes).
- [x] 2.3 Wire capture-phase keyboard routing in `on_key_capture`: popover modal interception (`Esc`, `⌘B`, `↑`/`↓`, `Return`, `1`–`9`, `Backspace`/`Delete`, `⌘D`) and workspace shortcuts (`⌘B`, `⌘D`, `⇧⌘H`, `⇧⌘D`, `⇧⌘O`, `⌥⌘L`, `⇧⌘A`) while preserving existing shortcut precedence and conflict-banner guards.
- [x] 2.4 Add unit tests in `src/app.rs` covering `⌘D` bookmark toggle & deduplication, Finder Quick Access shortcuts, popover keyboard navigation (`↑`/`↓`, `Return`, `1`–`9`, `Backspace` remove, `Esc`), conflict/editor coordination, and end-to-end save/reload with missing-directory fallback using temp directories.

## 3. Top-Bar Trigger and Anchored Popover UI (`src/ui.rs`)
- [x] 3.1 Add the compact `"bookmarks-trigger"` button in `top_bar` trailing controls and render the anchored outside-click scrim (`El::anchored_backdrop`) + floating dark popover (`El::anchored_fit`) in `ui::view` when `state.bookmarks_popover.is_some()`.
- [x] 3.2 Render **Quick Access** and **Bookmarks** sections with `1`–`9` shortcut badges, highlighted selection row, side-by-side row jump area and clickable remove (`×`) button (preventing nested press ambiguity), empty-bookmarks hint, and footer toggle button (`Bookmark Current Folder` / `Remove Current Folder Bookmark`).
- [x] 3.3 Add Rune `Runtime` UI tests in `src/ui.rs` verifying trigger click open, backdrop click dismiss, clicking Quick Access & Bookmarks rows, clicking remove (`×`) without triggering navigation, and `1`–`9` / `Esc` keyboard interactions.

## 4. Startup Restoration, Window Geometry, Menu Bar, Scenes, and Docs (`src/main.rs`, `README.md`)
- [x] 4.1 Update `src/main.rs` to load persisted state before creating `AppSpec` (bypassed when headless CLI flags are present), apply restored logical `window_size`, hook `.on_window_geometry`, `.on_close`, and `.on_quit` for zero-redraw geometry tracking and exit flush, add `Go` menu items (`Bookmarks…`, `Toggle Bookmark`, `Home`, `Desktop`, `Documents`, `Downloads`, `Applications`) with unit test coverage, and register a deterministic `bookmarks-popover` headless scene.
- [x] 4.2 Update `README.md` features and keyboard shortcut table for Bookmarks popover (`⌘B`, `⌘D`), Quick Access shortcuts (`⇧⌘H`, `⇧⌘D`, `⇧⌘O`, `⌥⌘L`, `⇧⌘A`), and lightweight state persistence.

## 5. Verification
- [x] 5.1 Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `rune check`, and headless snapshots (`--scene default` and `--scene bookmarks-popover`, confirming `at-rest frames 0` and inspecting rendered screenshots), then run `codegraph sync`.
