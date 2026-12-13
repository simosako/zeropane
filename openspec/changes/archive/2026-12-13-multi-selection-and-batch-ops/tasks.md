# Tasks

## 1. Per-Pane Multi-Selection Model

- [x] 1.1 Extend `PaneState` in `src/pane.rs` with `selected_paths: HashSet<PathBuf>`, `selection_anchor: Option<usize>`, range selection (`extend_selection_up`, `extend_selection_down`, `select_range_to`), toggle (`toggle_selection_at` with Finder-style seeding), `select_all`, `clear_selection`, `prune_selection_to_visible`, `is_row_selected` / `is_multi_selected`, `action_targets`, and `selected_summary`; ensure `..` is always excluded and re-sorting/hiding preserves or prunes selection cleanly; verify with `cargo test pane::`.

## 2. Batch Trash & Conflict Primitives

- [x] 2.1 Add `OpOutcome::TrashedBatch { trashed, errors }` and `trash_entries(paths: &[PathBuf])` in `src/ops.rs` so multi-item Trash deletions execute sequentially off the UI thread and aggregate per-item errors cleanly; verify with `cargo test ops::`.

## 3. Application Batch Operations & Keyboard/Pointer Routing

- [x] 3.1 Extend `ActiveOp` and `ConflictPrompt` in `src/app.rs` with `BatchProgress` (`total`, `completed`, `skipped`, `errors`, `apply_all`) and `BatchConflictAction` (`KeepBoth`, `Overwrite`, `Skip`), updating `trigger_cross_pane_transfer`, `trigger_trash_selected`, `copy_selected_to_clipboard`, `handle_clipboard_files`, `resolve_conflict`, `skip_conflict`, `toggle_conflict_apply_all`, and `finish_op_outcome` to execute multi-item batches and report consolidated summaries; verify with `cargo test app::`.
- [x] 3.2 Wire `⇧↑` / `⇧↓` range selection, `⌘A` select all, `Esc` multi-selection clearing, and `cmd_click_row` / `shift_click_row` in `src/app.rs` (plus `S` Skip and `A` Apply to All keys in the batch conflict banner, while ensuring `⌘A` inside focused text inputs continues to select text); verify with Rune `Runtime` tests in `src/app.rs` (`cargo test app::`).

## 4. Multi-Selection UI, Batch Conflict Banner, Headless Scenes & Docs

- [x] 4.1 Update `src/ui.rs` to wire `.on_press_with(Mods::CMD, ...)` and `.on_press_with(Mods::SHIFT, ...)` on `entry_row`, render distinct multi-selected row highlights, show multi-selection count and combined file size in `format_status_summary`, and render `[S] Skip` and `[A] Apply to All` controls in `conflict_banner` for batch transfers; verify with `cargo test ui::`.
- [x] 4.2 Add deterministic `multi-select` and `conflict-batch` headless scenes in `src/main.rs` and update `README.md` with multi-selection shortcuts (`⇧↑`/`⇧↓`, `⌘+Click`, `⇧+Click`, `⌘A`, `Esc`) and batch conflict controls; verify with headless scene snapshots (`--scene multi-select`, `--scene conflict-batch`).

## 5. End-to-End Quality & Headless Verification

- [x] 5.1 Run full static, test, and headless verification: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `rune check`, headless snapshot inspection (`default`, `multi-select`, `conflict-batch`, confirming `at-rest frames 0`), and `codegraph sync`.
