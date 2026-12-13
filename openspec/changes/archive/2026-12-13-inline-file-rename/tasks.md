# Tasks

## 1. Rename Validation, Selection Range, and Execution in `src/ops.rs`

- [x] 1.1 Add `OpOutcome::Renamed { old_path, new_path }`, `rename_selection_end`, `validate_rename_name`, `rename_would_collide`, and `execute_rename` (supporting macOS APFS case-only renames via `(dev, ino)` inode identity while rejecting distinct-entry collisions and invalid names) to `src/ops.rs`; verify with `cargo test ops::`.

## 2. Inline Rename State and Key Routing in `src/app.rs`

- [x] 2.1 Add `RENAME_INPUT_KEY`, `RenameMeta`, `rename: Option<RenameMeta>`, `rename_edit: TextEdit`, `start_rename` (`F2`), `submit_rename`, `cancel_rename`, and `clear_rename_error` to `AppState` in `src/app.rs`, route `Key::Function(2)` in `on_key_capture` (ignoring `..` and guarding busy/conflict states), handle `OpOutcome::Renamed` to refresh matching panes (including rewriting opposite-pane `cwd` when inside a renamed directory) and resync open Quick Look previews, and cancel cleanly on `Escape`/pane switches/row clicks/path jump/conflicts; verify with `cargo test app::`.

## 3. In-Row Inline Rename UI and Headless Scene

- [x] 3.1 Render the compact single-line `text_input` inside the active selected row of `virtual_entry_list` in `src/ui.rs` (including rename state in `virtual_rows_version` only while renaming, preserving `ROW_HEIGHT`, and suppressing double-click activation on the renaming row), add the deterministic `inline-rename` scene in `src/main.rs`, and verify with `cargo test ui::` covering `F2` stem pre-selection, typing + `Return` rename, invalid/collision error preservation, and `Escape` cancellation in headless Rune `Runtime`.

## 4. End-to-End Verification

- [x] 4.1 Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `rune check`, headless Rune snapshot verification (`--scene default` confirming `at-rest frames 0` and `--scene inline-rename` visually verified), and `codegraph sync`.
