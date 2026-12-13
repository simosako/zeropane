# Proposal

## Why

Everyday file organization—such as cleaning up `~/Downloads`, moving a group of screenshots, or copying multiple source files to another folder—currently requires repeating single-item `F5` / `F6` / `F8` / `⌘C` operations one file at a time. Adding Finder-familiar multi-selection and safe batch execution unlocks bulk workflows while also laying the exact foundation needed for Change 11's right-click context menus without rework.

## What Changes

- **Per-pane multi-selection model**: Support independent multi-item selection in each pane (always excluding the synthetic `..` parent row) via `⇧↑` / `⇧↓` (range extend/contract), `⌘+Click` (toggle individual item), `⇧+Click` (contiguous range select from anchor), `⌘A` (select all visible entries), and `Esc` (clear multi-selection). Plain cursor movement, plain clicks, type-ahead, and directory navigation return cleanly to standard single-item selection.
- **Visual feedback & status summary**: Highlight all selected rows distinctly in virtualized pane listings (preserving active vs. inactive pane styling and cursor focus emphasis) and show selection count plus total file size in the bottom status bar (e.g., `10 items • 3 selected (12.4 MB)`).
- **Batch file operations**: Extend cross-pane copy (`F5`), cross-pane move (`F6`), Move to Trash (`F8` / `⌘⌫`), and macOS clipboard copy (`⌘C`) to act on all selected entries in display order off the UI thread, clearing multi-selection upon completion and consolidating status/error summaries.
- **Batch destination conflict resolution**: Extend the inline conflict banner for multi-item transfers with `[S] Skip` (skip the conflicting entry and continue the batch) and an `[A] Apply to All` option so users can resolve repeated collisions across many files without repetitive prompts, while keeping single-item conflict prompts unchanged.
- **Headless verification & documentation**: Add deterministic `multi-select` and `conflict-batch` headless verification scenes, comprehensive unit/Runtime tests, and updated keyboard shortcuts in `README.md`.

## Capabilities

### New Capabilities

### Modified Capabilities
- `directory-browsing`: Add independent per-pane multi-selection (`⇧↑`/`⇧↓`, `⌘+Click`, `⇧+Click`, `⌘A`, `Esc` clear) that excludes `..`, survives in-memory re-sorting, prunes hidden/deleted items cleanly, and keeps Quick Look synchronized with the focused cursor row.
- `file-operations`: Extend cross-pane copy (`F5`), move (`F6`), Move to Trash (`F8` / `⌘⌫`), clipboard copy (`⌘C`), and inline conflict resolution (`Skip` and `Apply to All`) to execute cleanly on multi-selected batches off the UI thread with consolidated completion and error summaries.
- `dual-pane-workspace`: Display multi-selection row highlights and multi-item selection count + total file size in the bottom status bar.

## Impact

- **Code**:
  - `src/pane.rs`: Add `selected_paths: HashSet<PathBuf>` and `selection_anchor: Option<usize>` with range/toggle/select-all/clear/prune helpers and `action_targets()` / `selected_summary()` accessors.
  - `src/ops.rs`: Add `OpOutcome::TrashedBatch` and `trash_entries` for single-pass off-thread batch Trash deletion with per-item error aggregation.
  - `src/app.rs`: Wire `⇧↑`/`⇧↓`, `⌘A`, `Esc` selection clearing, `cmd_click_row` / `shift_click_row`, batch transfer queueing with `BatchStats` + `apply_all_resolution` + `Skip`, batch clipboard copy, and batch Trash.
  - `src/ui.rs` & `src/main.rs`: Wire Rune's `.on_press_with(Mods::CMD, ...)` and `.on_press_with(Mods::SHIFT, ...)` on rows, render multi-selected row styling, update `format_status_summary`, render batch conflict banner actions (`Skip`, `Apply to All`), and add `multi-select` / `conflict-batch` headless scenes.
- **Dependencies**: Zero new crate dependencies (`std::collections::HashSet` + existing Rune APIs only).
- **Performance & Memory**: `HashSet<PathBuf>` holds only explicitly multi-selected paths (empty during standard single-item browsing), zero background timers, and zero idle redraws.
