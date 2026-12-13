# Design

## Context

`zeropane` v0.1.0 renders two independent `PaneState` lists (`src/pane.rs`) loaded asynchronously by `fs::read_directory_entries` (`src/fs.rs`), coordinated by `AppState` (`src/app.rs`), and rendered with Rune's `El::virtual_rows` (`src/ui.rs`). Currently:
- `DirEntry` stores pre-formatted `size_label` and `modified_label`, and raw `size_bytes: Option<u64>`, but drops the raw `SystemTime` modification timestamp after formatting.
- `fs::read_directory_entries` always returns all directory entries (including dotfiles) hardcoded to `Name` ascending order.
- `ui::column_headers` renders static non-interactive headers with a hardcoded `^` arrow on `Name`.
- `AppState` already has proven single-line Rune `TextEdit` flows for top-bar direct path jump (`path_jump` / `path_jump_edit`) and inline row rename (`rename` / `rename_edit`), plus off-thread mutation execution via `rune::task::spawn` and `OpOutcome`.

See `proposal.md` for motivation and the delta specs for behavioral requirements.

## Goals / Non-Goals

**Goals:**
- Support non-blocking inline new folder creation (`⇧⌘N` / `F7`) with unique default naming, validation, and automatic selection.
- Support dotfiles visibility toggling (`⇧⌘.`, visible by default) and independent per-pane column sorting (`Name`, `Size`, `Date Modified`, ascending/descending) with **zero disk I/O**, **zero entry cloning**, and **zero idle redraws**.
- Keep memory footprint flat by storing each loaded `DirEntry` exactly once per pane regardless of whether dotfiles are hidden or visible.
- Keep zero new crate dependencies (`std` + existing Rune APIs only) and `#![forbid(unsafe_code)]`.

**Non-Goals:**
- Persisting `show_hidden` or per-pane sort settings across app launches (scheduled for Change 12: `bookmarks-popover-and-state-persistence`).
- Multi-selection or batch folder operations (scheduled for Change 10: `multi-selection-and-batch-ops`).
- Recursive directory size calculation for `Size` sorting (directories stay `--` / `size_bytes: None` and tie-break by `Name` ascending so sorting remains instant and lightweight).
- macOS `UF_HIDDEN` / Finder flag queries via unsafe FFI; hidden visibility in this change targets Unix dotfiles (`name.starts_with('.')`, excluding `..`).

## Decisions

### 1. Zero-Duplication In-Memory Hidden Partition (`entries` + `hidden_entries`)
- **Decision**: Add `hidden_entries: Vec<DirEntry>` and `sort: SortSpec` to `PaneState`, and add `modified_at: Option<SystemTime>` to `DirEntry`.
  - When `show_hidden == true` (default), all loaded entries reside in `pane.entries` and `pane.hidden_entries` is empty (0 extra bytes).
  - When `show_hidden == false`, entries matching `is_hidden_entry(entry)` (`entry.kind != EntryKind::Parent && entry.name.starts_with('.')`) are moved (not cloned) into `pane.hidden_entries` via a single linear pass, and `pane.entries` is sorted in place.
  - When toggled back to `true`, `pane.hidden_entries` is drained back into `pane.entries` and sorted in place.
  - On `apply_load_result`, incoming entries are partitioned according to the current `show_hidden` flag and sorted according to `pane.sort`.
- **Rationale**: Every `DirEntry` exists in memory exactly once—no shadow `all_entries` copy—while keeping `pane.entries` as the exact visible slice expected by `ui.rs` and existing tests. Both `⇧⌘.` and column sort toggles complete in sub-millisecond memory operations with zero disk I/O.
- **Alternatives considered**:
  - *Re-reading the directory on every toggle/sort*: Unnecessary disk I/O, latency, and risk of race conditions during rapid toggles.
  - *Keeping `all_entries: Vec<DirEntry>` plus cloned `entries: Vec<DirEntry>`*: Doubles memory allocation for large directories.
  - *Keeping `all_entries` plus `visible_indices: Vec<usize>`*: Requires rewriting every `.entries` consumer across `pane.rs`, `ui.rs`, and tests for minimal benefit compared to the zero-clone partition.

### 2. Per-Pane `SortSpec` and Deterministic Comparator
- **Decision**: Define in `src/fs.rs`:
  - `SortColumn { Name, Size, Modified }`
  - `SortDirection { Ascending, Descending }`
  - `SortSpec { pub column: SortColumn, pub direction: SortDirection }` with `Default` = `Name / Ascending`.
  - Intuitive initial direction helper `SortColumn::default_direction()`:
    - `Name` → `Ascending`
    - `Size` → `Descending`
    - `Modified` → `Descending`
  - `sort_entries(entries: &mut [DirEntry], spec: SortSpec)` comparator:
    1. `EntryKind::sort_group()` always ascending (`Parent (0)` < `Directory (1)` < `AppBundle | File (2)`).
    2. Primary key by `spec.column`, ordered by `spec.direction`:
       - `Name`: `name.to_lowercase()` then raw `name` (reversed when `Descending`).
       - `Size`: `size_bytes` (`Option<u64>`, where `None < Some(0)` so files with sizes appear above `--` entries when descending and below when ascending).
       - `Modified`: `modified_at` (`Option<SystemTime>`, where `None < Some(ts)` so known timestamps sort cleanly).
    3. Deterministic tie-breaker: case-insensitive `Name` ascending, then raw `name` ascending.
- **Rationale**: Directories stay grouped above files and `..` stays pinned at index 0 in every sort mode, while directories (which have `size_bytes == None`) remain cleanly alphabetical under `Size` sort instead of scrambling.
- **Keyboard shortcuts**: `⌃⌘1` (`Name`), `⌃⌘2` (`Size`), `⌃⌘3` (`Date Modified`) on the active pane. Clicking any column header activates that pane and applies `toggle_sort_column(side, col)` (toggling direction if already active, otherwise switching to `col.default_direction()`).

### 3. Inline New-Folder Creation Bar Inside the Active Pane
- **Decision**: Render the new-folder editor as a compact bordered row directly below `column_headers` (above `pane_content`) in the active pane when `state.new_folder` targets that pane, backed by `NewFolderMeta { side, parent_dir, error }` and owned `new_folder_edit: TextEdit` with stable key `NEW_FOLDER_INPUT_KEY = "new-folder-input"`.
  - Triggered by `⇧⌘N` or `F7` (and macOS `File > New Folder` menu item).
  - Prefills `ops::default_new_folder_name(&cwd)` (`"untitled folder"`, or `"untitled folder 2"`, etc. via `unique_sibling_path`) with full-text selection (`anchor = 0, focus = len`, `.select_all_on_focus(true)`), matching Finder's immediate type-to-replace or press-Return workflow.
  - Reuses shared entry-name validation (`ops::validate_entry_name` — shared with rename) plus destination existence check (`symlink_metadata(&parent.join(trimmed)).is_ok()`).
  - Executes `ops::execute_create_folder(&parent_dir, &trimmed)` (`std::fs::create_dir`) off the UI thread via `rune::task::spawn`, returning `OpOutcome::CreatedFolder { path }`.
  - On completion, refreshes every pane whose `cwd` matches `parent_dir`, selects the newly created folder name in the target pane (and scrolls it into view when visible), and shows a status confirmation (`Created folder "<name>"`, or `Created hidden folder "<name>" (dotfiles hidden)` if `starts_with('.') && !show_hidden`).
- **Rationale**: Placing the creation bar directly beneath the active pane's column headers works cleanly even in empty directories, keeps virtualized row indices untouched, clearly indicates which pane receives the new folder, and never collides with `path_jump` (top bar) or `rename` (row cell). Mutual exclusion: opening `new_folder` cancels `path_jump` and `rename`, and vice versa.
- **Alternatives considered**:
  - *Injecting a synthetic editable row into `pane.entries`*: Complicates virtual row indexing, selection clamping, and error recovery if the directory is empty or scrolled.
  - *Reusing the top bar*: Ambiguous which pane receives the folder and conflicts visually with `path_jump`.

### 4. Keyboard Routing & macOS Menu Integration
- **Decision**:
  - In `AppState::on_key_capture`:
    - `⇧⌘N` (`cmd_shift_only && is_letter_key(..., 'n')`) and `Key::Function(7)` (`no_mods`) → `start_new_folder(tx)`.
    - `⇧⌘.` (`cmd_shift_only && is_period_key(&ev.key, tx.key_base())`) → `toggle_show_hidden(tx)`, where `is_period_key` checks `key_base == Some('.')`, `Key::Command('.')`, or `Key::Text(".") | Key::Text(">")` so US/JIS shifted period events work reliably on macOS.
    - `⌃⌘1` / `⌃⌘2` / `⌃⌘3` (`cmd_ctrl_only && is_digit_key(..., '1'|'2'|'3')`) → `toggle_sort_column(self.active, column, tx)`.
  - In `src/main.rs`: Add `MenuItem::new` items under `"File"` (`New Folder`, `.key_equivalent("cmd+shift+n").keys_first()`) and `"View"` (`Toggle Hidden Files`, `.key_equivalent("cmd+shift+.").keys_first()`) alongside `.standard_menus()` and `MenuItem::about(...)`. Using `.keys_first()` displays native macOS shortcuts (`⇧⌘N`, `⇧⌘.`) in the menu bar while routing key presses to the window first so `on_key_capture` and focused text fields handle them cleanly without double-firing.
  - In `src/ui.rs`: Add a compact clickable `Hidden Off` pill in `top_bar` immediately left of `active-pane-badge` whenever `!state.show_hidden`. Keep `STATUS_SHORTCUT_HINTS` concise (include `[F7] New Folder` or `[⇧⌘N] New Folder` while checking layout width at 1120px headless snapshot so nothing clips).

## Risks / Trade-offs

- **[Shifted punctuation key codes across macOS keyboard layouts (`⇧⌘.`)]** → Handle both `tx.key_base() == Some('.')` and `Key::Command('.')` / `Key::Text(".")` / `Key::Text(">")` in `is_period_key`, and cover both forms in `Runtime` unit tests.
- **[`DirEntry::from_parts` signature change]** → Adding `modified_at: Option<SystemTime>` touches deterministic scene builders and unit tests; keep a clean helper or pass `Option<SystemTime>` explicitly so scenes can also demonstrate `Date Modified` sorting deterministically.
- **[Creating a dotfile folder while hidden files are off]** → Because the newly created `.folder` is filtered into `hidden_entries` on refresh, `pending_select_name` will not find it in `entries`; handle this gracefully by keeping cursor proximity and surfacing `"Created \".name\" (hidden — press ⇧⌘. to show)"` in `status_notice`.
- **[Selection tracking across sort/hide changes]** → Capture the currently selected entry's `name` (or `path`) before re-partitioning/re-sorting, then re-locate it in `entries`, clamping to the previous index if it became hidden, calling `sync_active_scroll(tx)`, and refreshing an open Quick Look preview if the selected path changed.
