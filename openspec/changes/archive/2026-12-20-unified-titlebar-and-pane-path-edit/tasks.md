# Tasks

## 1. Per-Pane Path Jump State & Activation

- [x] 1.1 Add `AppState::open_path_jump_for(&mut self, side: PaneSide, tx: &mut Tx)` in `src/app.rs` (activating `side` first, cancelling conflicting inline editors/popovers, prefilling and focusing `PATH_JUMP_INPUT_KEY`) and delegate `open_path_jump` to it; add unit tests verifying opening path jump for both active and inactive panes, switching panes cancels open edits, and conflict banners block opening (`cargo test path_jump`).

## 2. Unified Titlebar & Removal of Global Top Bar

- [x] 2.1 Refactor `titlebar` in `src/ui.rs` to separate a flexible draggable region (`titlebar-drag` with `.window_drag()`) from a non-draggable trailing controls row (`titlebar-trailing`) hosting the conditional `hidden-files-indicator` (`Hidden Off`) and `bookmarks-trigger` (icon + `Bookmarks` label), and remove `top_bar`, `top_bar_path_jump`, `active-pane-badge`, and unused `theme::TOOLBAR_HEIGHT` in `src/theme.rs`; update titlebar, hidden-files, and bookmarks-popover UI tests to verify `top-bar` and `active-pane-badge` are absent while `bookmarks-trigger`, anchored popover, and `hidden-files-indicator` work from the titlebar (`cargo test ui::tests`).

## 3. Inline Per-Pane Path Header & Contextual Status Bar

- [x] 3.1 Update `pane_header` in `src/ui.rs` so both `pane-left-path` and `pane-right-path` are hoverable, clickable triggers calling `open_path_jump_for(side, tx)` and swap cleanly into a compact `pane_path_jump` input (`path-jump-bar` with `PATH_JUMP_INPUT_KEY` and error border state) while keeping the active dot and `< >` Back/Forward controls intact; add UI tests verifying clicking either active or inactive pane paths enters inline edit mode on the clicked pane and submits/cancels cleanly (`cargo test path_jump_ui`).
- [x] 3.2 Update `status_bar` and `format_status_summary` in `src/ui.rs` to display `PATH_JUMP_STATUS_HINTS` (`[Return] Go   [Esc] Cancel`) in `status-shortcuts` whenever `state.path_jump.is_some()`, restore `STATUS_SHORTCUT_HINTS` when closed, and render `path_jump.error` in `status-summary` with `p.error_text` color; update/add UI tests covering status bar hints and invalid-path error reporting (`cargo test status_bar` and `cargo test path_jump_ui`).

## 4. Integration, Quality Gates & Headless Visual Verification

- [x] 4.1 Verify `scene_path_jump` and default/bookmarks/hidden-off scenes render cleanly with Rune headless `--tree` and `--snap`, confirming no clipping, clean popover anchoring under the titlebar trigger, and clean per-pane inline path editing (`cargo run -- --scene default --tree`, `cargo run -- --scene path-jump --tree`, and `--snap` visual check).
- [x] 4.2 Run full quality gates (`cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test`) and verify all checks pass cleanly.
