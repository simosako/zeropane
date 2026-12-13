# Tasks: history-and-quick-filter

## 1. Per-Pane Directory History & In-Memory Filter State (`src/pane.rs`)

- [x] 1.1 Add bounded per-pane navigation history (`HistoryEntry`, `back_history`, `forward_history`, capped at 64 entries per stack) with `can_go_back`, `can_go_forward`, `record_history`, `pop_back_push_forward`, `pop_forward_push_back`, and prefix rewrite helpers in `src/pane.rs`, and verify stack bounds, duplicate skipping, forward-stack clearing, and cursor-name retention with unit tests (`cargo test pane::`).
- [x] 1.2 Replace `hidden_entries` with unified zero-clone `stashed_entries` plus `filter_query` / `filter_open` state and `repartition_entries` / `set_filter_query` / `clear_filter` / `unfiltered_item_count` in `src/pane.rs` (keeping `..` visible, composing cleanly with `show_hidden`, `sort`, in-place refresh, and multi-selection pruning, and resetting on `begin_navigation`), and verify filtering, selection preference, sorting/hidden composition, and clear behavior with unit tests (`cargo test pane::`).

## 2. Workspace Routing, Shortcuts & Menu Integration (`src/app.rs`, `src/main.rs`)

- [x] 2.1 Wire `go_back` (`⌘[`) and `go_forward` (`⌘]`) navigation, history recording in `navigate_pane`, and rename prefix rewriting in `src/app.rs`, and verify independent per-pane back/forward traversal, cursor restoration, missing-folder error recovery, and no-op bounds with `AppState` / Rune `Runtime` tests (`cargo test app::`).
- [x] 2.2 Wire per-pane quick-filter `TextEdit` states (`left_filter_edit` / `right_filter_edit`), `open_quick_filter` (`⌘F`), live `update_filter_query`, `submit_quick_filter`, `clear_quick_filter`, `Esc` priority ordering, pane-switch retention for non-empty filters vs auto-close for empty filters, and Quick Look synchronization in `src/app.rs`, and verify keyboard workflows (`⌘F`, live typing, `↑`/`↓`, `Return`, `Space`, `⌘A`, `Esc`, directory navigation reset) with tests (`cargo test app::`).
- [x] 2.3 Add `Go` → `Back` (`cmd+[`), `Go` → `Forward` (`cmd+]`), and `View` → `Filter…` (`cmd+f`) menu items plus deterministic `quick-filter` headless scene in `src/main.rs`, and update `README.md` with the new shortcuts; verify menu shortcut parsing and clean non-duplicated menus via `cargo test`.

## 3. Pane Header Controls & Inline Filter UI (`src/ui.rs`)

- [x] 3.1 Add compact Back (`‹`) and Forward (`›`) history buttons to `pane_header` and render the on-demand `quick_filter_bar` (text input, live match counter `N of M` / `0 matches`, clickable `×` clear button) plus filtered empty-match message in `src/ui.rs`, and verify layout, click activation, disabled/enabled states, and live filtering via Rune `Runtime` UI tests (`cargo test ui::`).

## 4. Integration & Quality Verification

- [x] 4.1 Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `rune check`, headless visual verification (`--scene default` and `--scene quick-filter` confirming `at-rest frames 0`), and `codegraph sync`.
