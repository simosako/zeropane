# Tasks

## 1. Filesystem Sorting & Hidden-Entry Primitives

- [x] 1.1 Extend `DirEntry` in `src/fs.rs` with `modified_at: Option<SystemTime>` and add `SortColumn`, `SortDirection`, `SortSpec`, `is_hidden_entry`, and `sort_entries` (keeping `..` first, directories grouped before files/`.app` bundles, and deterministic `Name` ascending tie-breaking); verify with `cargo test fs::` covering `Name`, `Size`, and `Date Modified` in both directions plus dotfile classification.
- [x] 1.2 Extend `PaneState` in `src/pane.rs` with per-pane `sort: SortSpec`, zero-duplication `hidden_entries: Vec<DirEntry>` partition, `apply_load_result` aware of `show_hidden`, `set_show_hidden`, and `toggle_sort_column` (preserving selected entry identity, scroll clamping, and revision bumps); verify with `cargo test pane::` covering zero-I/O hide/reveal, selection tracking/clamping, and independent per-pane sort order.

## 2. Non-Blocking New Folder Operation

- [x] 2.1 Add `OpOutcome::CreatedFolder { path }`, shared entry-name validation, `default_new_folder_name` (unique `untitled folder` naming), and `execute_create_folder` in `src/ops.rs`; verify with `cargo test ops::` covering folder creation, unique default names, invalid names (empty, `.`, `..`, `/`, NUL), and collision rejection.

## 3. Application State, Keyboard Routing & Menu Actions

- [x] 3.1 Wire `show_hidden: bool` (default `true`), `toggle_show_hidden`, `toggle_sort_column`, `new_folder: Option<NewFolderMeta>` + `new_folder_edit: TextEdit`, `start_new_folder`, `clear_new_folder_error`, `cancel_new_folder`, `submit_new_folder`, and `OpOutcome::CreatedFolder` handling in `src/app.rs` (including mutual exclusion with `path_jump`/`rename`, Quick Look sync, and hidden-dotfile creation notice); verify with `cargo test app::`.
- [x] 3.2 Route `⇧⌘N` / `F7` (new folder), `⇧⌘.` (toggle hidden files across shifted `.` / `>` key representations), and `⌃⌘1` / `⌃⌘2` / `⌃⌘3` (sort active pane by Name/Size/Date Modified) in `AppState::on_key_capture`, and add `New Folder` and `Toggle Hidden Files` menu items in `src/main.rs` without duplicating standard macOS items; verify with Rune `Runtime` tests in `src/app.rs` (`cargo test app::`).

## 4. UI Rendering, Headless Scenes & Documentation

- [x] 4.1 Update `src/ui.rs` to render interactive clickable column headers with dynamic active sort direction arrows (`^` / `v`), the inline new-folder creation bar directly below the active pane's column headers, the clickable top-bar `Hidden Off` indicator when dotfiles are hidden, and updated `STATUS_SHORTCUT_HINTS`; verify with `cargo test ui::` covering header click sorting, hidden indicator visibility/toggle, and new-folder inline editor rendering.
- [x] 4.2 Add deterministic headless scenes in `src/main.rs` (e.g., `new-folder` and `sorted-hidden`) and update `README.md` with the new shortcuts (`⇧⌘N` / `F7`, `⇧⌘.`, `⌃⌘1` / `⌃⌘2` / `⌃⌘3`) and feature bullets; verify with `cargo run -- --scene new-folder --tree` and `cargo run -- --scene sorted-hidden --tree`.

## 5. End-to-End Quality & Headless Verification

- [x] 5.1 Run full static and test verification: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `rune check`, and headless snapshot/frame-settling checks (`--scene default`, `--scene new-folder`, `--scene sorted-hidden`, confirming `at-rest frames 0`), plus `codegraph sync`.
