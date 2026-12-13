# Design

## Context

`zeropane` currently models selection as a single `selected: usize` cursor index in `PaneState` (`src/pane.rs`). File transfers (`src/app.rs`) already use a `VecDeque<QueuedTransfer>` queue in `ActiveOp` and `ConflictPrompt` (originally introduced for multi-file clipboard paste), while cross-pane `F5`/`F6`, Trash (`F8` / `⌘⌫`), and clipboard copy (`⌘C`) currently collect only the single `selected_entry()`. Rune natively provides `El::on_press_with(Mods::CMD, ...)` and `El::on_press_with(Mods::SHIFT, ...)` for modifier-aware row clicks without interfering with plain `on_press` or double-click handling.

See `proposal.md` for motivation and the delta specs for behavioral requirements.

## Goals / Non-Goals

**Goals:**
- Add independent per-pane multi-selection (`⇧↑`/`⇧↓`, `⌘+Click`, `⇧+Click`, `⌘A`, `Esc` clear) backed by a lightweight `HashSet<PathBuf>` that stays empty during standard single-item browsing.
- Extend `F5`, `F6`, `F8`/`⌘⌫`, and `⌘C` to operate on all selected entries in display order off the UI thread.
- Upgrade `ConflictPrompt` and `conflict_banner` for batch transfers with `[S] Skip` and `[A] Apply to All` while keeping single-item conflict prompts visually and behaviorally unchanged.
- Maintain zero new crate dependencies, `#![forbid(unsafe_code)]`, and zero idle redraws.

**Non-Goals:**
- Marquee / rubber-band drag selection (pointer drag-to-select is deferred).
- Right-click context menu integration (scheduled immediately next as Change 11: `context-menu-mouse-actions`, building directly on `PaneState::action_targets()` and `is_row_selected()`).
- Batch inline rename (pressing `F2` during multi-selection clears multi-selection or renames the focused cursor entry cleanly).
- Recursive directory byte-size summation in the status bar (only regular files' `size_bytes` are summed so status rendering stays O(N) in memory with zero disk I/O).

## Decisions

### 1. Path-Keyed Multi-Selection Set + Focus Cursor in `PaneState`
- **Decision**: Keep `pub selected: usize` as the focus cursor (preserving full compatibility with scrolling, Quick Look, rename, and existing tests), and add to `PaneState`:
  - `selected_paths: HashSet<PathBuf>` (always empty during single-item selection; never contains `EntryKind::Parent`).
  - `selection_anchor: Option<usize>` (anchor row for `⇧↑`/`⇧↓` and `⇧+Click` range operations).
  - `selection_rev` folded into `pane.bump_revision()` so `El::virtual_rows_version` automatically repaints changed rows.
- **Semantics**:
  - `is_multi_selected(&self, index: usize) -> bool`: true iff `entries.get(index)` exists, is not `Parent`, and `selected_paths.contains(&entry.path)`.
  - `is_row_selected(&self, index: usize) -> bool`: `index == self.selected || self.is_multi_selected(index)`.
  - `action_targets(&self) -> Vec<DirEntry>`: if `!selected_paths.is_empty()`, returns all entries in display order whose path is in `selected_paths` (excluding `Parent`); otherwise returns `selected_entry()` if non-`Parent`.
  - `selected_summary(&self) -> (usize, u64, usize)`: `(selected_count, total_file_bytes, selected_file_count)` computed over `action_targets()` (or directly without allocating a `Vec`!).
  - **Seeding on first `⌘+Click`**: When `selected_paths.is_empty()` and the user `⌘+Click`s row `idx != self.selected`, seed the previously focused row (if non-`Parent`) into `selected_paths` first, then insert `idx`, matching macOS Finder's mental model. If `idx == self.selected` while `selected_paths.is_empty()`, add `idx` to `selected_paths` (or toggle it cleanly).
  - **Range selection (`extend_selection_to(target_idx)`)**: If `selection_anchor` is `None`, set it to `self.selected`. Replace `selected_paths` with all non-`Parent` entries in `anchor.min(target_idx)..=anchor.max(target_idx)` and set `self.selected = target_idx`.
  - **Pruning**: On `set_show_hidden`, `set_sort`, and `apply_load_result` (in-place refresh), `prune_selection_to_visible()` drops any path no longer present in `self.entries` and clears `selection_anchor` if out of bounds. Full directory navigation (`begin_navigation`) clears `selected_paths` and `selection_anchor`.
- **Rationale**: Keying by `PathBuf` means re-sorting a pane never corrupts multi-selection, while keeping `selected_paths` empty in single-item mode guarantees zero overhead and 100% compatibility with existing navigation and Quick Look workflows.

### 2. Modifier-Aware Row Clicks via Rune `El::on_press_with`
- **Decision**: In `src/ui.rs` (`entry_row`), attach alongside `.on_press(...)`:
  - `.on_press_with(Mods::CMD, move |s: &mut AppState, tx: &mut rune::Tx| s.cmd_click_row(side, index, tx))`
  - `.on_press_with(Mods::SHIFT, move |s: &mut AppState, tx: &mut rune::Tx| s.shift_click_row(side, index, tx))`
  - When `is_renaming` is true, omit all three handlers just as before.
- **Rationale**: Rune's `on_press_with` already handles hit-testing, platform modifier folding (`Mods::CMD` = ⌘ on macOS), and mutual exclusion against plain `on_press`, preventing accidental double-click activation when toggling or range-clicking rows.

### 3. Batch Transfer Queue, `Skip`, and `Apply to All`
- **Decision**: Extend `src/ops.rs` and `src/app.rs`:
  - Add `BatchConflictAction { KeepBoth, Overwrite, Skip }` (keeping `ConflictResolution { KeepBoth, Overwrite }` for `ops::execute_transfer` so single-item API stays clean).
  - Add `BatchProgress` carried through `ActiveOp` and `ConflictPrompt`:
    - `total: usize`
    - `completed: usize`
    - `skipped: usize`
    - `errors: Vec<String>`
    - `apply_all: Option<BatchConflictAction>`
    - `affected_dirs: Vec<PathBuf>` (or refresh affected panes on completion/cancel)
  - Add `apply_to_all_checked: bool` on `ConflictPrompt` (default `false`), toggled by `[A]` key or clicking the `Apply to All` pill in `conflict_banner` when `is_batch` (`progress.total > 1`).
  - When `apply_all` is set (`Some(action)`), incoming `OpOutcome::Conflict(info)` auto-resolves without showing the banner—except if `action == Overwrite && !info.allow_overwrite`, in which case it falls back to prompting the user (never allowing destructive self-overwrite).
  - On `OpOutcome::Error(msg)` during a multi-item batch (`progress.total > 1`), record the error in `progress.errors` and continue remaining items instead of silently aborting the rest of the batch; report a consolidated summary at the end (`"Copied 3 items (1 failed: ...)"`).
  - **Batch Trash**: Add `OpOutcome::TrashedBatch { trashed: Vec<PathBuf>, errors: Vec<String> }` and `ops::trash_entries(paths: &[PathBuf]) -> OpOutcome` that trashes each path sequentially on a single background worker thread and returns one consolidated outcome so affected panes refresh once without flicker.
- **Rationale**: Single-item transfers (`total == 1`) produce the exact same conflict banner and status messages as before, while multi-item batches gain non-destructive `Skip`, `Apply to All`, single-refresh batch Trash, and clear consolidated summaries.

### 4. Keyboard Routing Precedence (`⇧↑`, `⇧↓`, `⌘A`, `Esc`)
- **Decision**: In `AppState::on_key_capture`:
  - Add `shift_only = ev.mods.shift && !ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt`.
  - `Key::Up if shift_only` → `extend_selection_up(tx)`
  - `Key::Down if shift_only` → `extend_selection_down(tx)`
  - `cmd_only && is_letter_key(&ev.key, tx.key_base(), 'a')` → `select_all_active(tx)`
  - `Key::Escape if no_mods`: keep priority order `preview` → `active multi-selection` → `type-ahead` (conflict banner and text inputs already intercept `Escape` earlier).
  - Inside `conflict_banner` capture branch: when `prompt.is_batch()`, handle `s`/`S` → `skip_conflict(tx)` and `a`/`A` → `toggle_conflict_apply_all()`.
  - Note: Rune's `.standard_menus()` includes Edit > Select All (`⌘A`); because `on_key_capture` runs when no text field is focused (and `tx.text_focused()` returns early so `⌘A` inside path jump / rename / new folder inputs still selects text!), pane `⌘A` works cleanly without interfering with text editing. Verify `⌘A` handling with `MenuItem::new("Select All", ...)` or standard menu `keys_first` behavior during implementation.

### 5. Distinct Multi-Selection Row Styling
- **Decision**: In `src/ui.rs` (`entry_row`):
  - Cursor row (`index == current_pane.selected`): existing `p.row_selected_active` (active pane) / `p.row_selected_inactive` (inactive pane) with leading dot.
  - Additional multi-selected rows (`is_multi_selected && index != current_pane.selected`):
    - Active pane: `p.row_selected_active.alpha(0.55)` background with `p.text_on_accent` text and leading accent dot so the full selection group is immediately scannable while the primary cursor row still stands out subtly.
    - Inactive pane: `p.row_selected_inactive` background.
  - `virtual_rows_version` includes `pane.revision` (bumped on every multi-selection mutation), ensuring immediate visual updates with zero extra allocations.

## Risks / Trade-offs

- **[macOS Edit > Select All (`⌘A`) menu equivalent interception]** → AppKit's standard Edit menu binds `⌘A` (`selectAll:`). Rune's standard Edit menu marks `selectAll:` as `keys_first`, or routes through `on_key_capture` when no text input is focused; verify live with `cargo run` and handle via `Key::Command('a')` + `is_letter_key` so both headless `Runtime` tests and live macOS runs select all rows cleanly while keeping `⌘A` inside `text_input` intact.
- **[`Apply to All` + `Overwrite` hitting a same-directory copy]** → Guard explicitly: if `apply_all == Some(Overwrite)` and `!info.allow_overwrite`, refuse silent self-overwrite and surface the conflict banner so data can never be destroyed.
- **[Large multi-selection clipboard text label]** → When copying `N > 1` items to the clipboard via `ClipboardContent::new(label).with_files(paths)`, pass a concise newline-joined filename list (or count summary) alongside the full `paths` vector so pasting in Finder transfers all files and pasting in text editors stays readable.
