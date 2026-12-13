# Design: history-and-quick-filter

## Context

See `proposal.md` for motivation and scope. Currently:
- `PaneState` (`src/pane.rs`) tracks `entries: Vec<DirEntry>` (visible rows rendered directly by `El::virtual_rows`) and `hidden_entries: Vec<DirEntry>` (dotfiles moved out when `show_hidden == false` without cloning).
- `AppState::navigate_pane` (`src/app.rs`) starts an off-thread directory load via `PaneState::begin_navigation` with generation fencing.
- `AppState` manages single-line Rune `TextEdit` states (`path_jump_edit`, `rename_edit`, `new_folder_edit`) with mutual exclusion when opening another inline editor and capture-phase shortcuts in `on_key_capture`.
- `src/ui.rs` renders `pane_header` (active dot + folder icon + path) and `pane_body` (`column_headers`, optional `new_folder_bar`, and `pane_content`).

Constraints: macOS-only, `#![forbid(unsafe_code)]`, zero new crates, zero background polling timers, zero entry cloning during filter/hidden toggles, and `at-rest frames 0` when idle.

## Goals / Non-Goals

**Goals:**
- Independent bounded per-pane navigation history (`back_history`, `forward_history`, cap 64) preserving previously selected entry names when navigating Back/Forward.
- Zero-clone, zero-I/O per-pane in-memory quick filtering (`filter_query`) that composes cleanly with `show_hidden`, per-pane `sort`, multi-selection, in-place refresh, and Quick Look.
- Ergonomic dual-pane keyboard & mouse UX: `⌘[` / `⌘]` + pane header `‹`/`›` buttons, `⌘F` + live filtering + `↑`/`↓` navigation while focused + `Return` to open immediately (`⇧Return` to focus filtered list without opening) + `Esc` / `×` / directory change to clear.
- Native macOS menu items (`Go` → `Back` / `Forward`, `View` → `Filter…`) with proper key equivalents.

**Non-Goals:**
- Persistent history across app restarts (deferred to Change 13 `bookmarks-popover-and-state-persistence`).
- Recursive/subtree search or regex/glob query engines (quick filter is strictly current-directory case-insensitive substring matching for instant O(N) zero-I/O speed).
- Global search bar permanently occupying top-bar height.

## Decisions

### 1. Bounded `HistoryEntry` stacks on `PaneState`
- **Choice**: Add `HistoryEntry { dir: PathBuf, selected_name: Option<String> }`, `back_history: VecDeque<HistoryEntry>`, and `forward_history: Vec<HistoryEntry>` to `PaneState` with `MAX_HISTORY_LEN = 64`.
- **Rationale**: `VecDeque` allows O(1) push/pop at the back and O(1) eviction from the front when exceeding 64 entries. Storing `selected_name` (non-parent entry name at the moment of departure) restores cursor proximity when going Back or Forward without caching stale directory listings in memory.
- **Navigation wiring**: Introduce an internal `HistoryMode` enum (`Record`, `Back`, `Forward`) for `AppState::navigate_pane_internal`:
  - `Record`: if `target_dir != current_cwd`, push current `{ cwd, selected_non_parent_name }` onto `back_history` (trimming front if full) and clear `forward_history`. Startup loads (`target_dir == current_cwd`) and re-navigating to the same path automatically avoid duplicate pushes.
  - `Back`: pop from `back_history`, push current onto `forward_history`, navigate to popped `dir` with `select_child_name = popped.selected_name`.
  - `Forward`: pop from `forward_history`, push current onto `back_history`, navigate to popped `dir` with `select_child_name = popped.selected_name`.
  - On inline folder rename (`refresh_panes_after_rename`), rewrite matching prefixes inside both panes' `back_history` and `forward_history` via the existing `rewrite_path_prefix` helper so history entries stay valid.
- **Alternatives considered**: Caching full `Vec<DirEntry>` per history entry was rejected to avoid unbounded memory growth and stale listings when files change externally.

### 2. Unified `stashed_entries` + `filter_query` in `PaneState` (zero cloning)
- **Choice**: Replace `hidden_entries: Vec<DirEntry>` with `stashed_entries: Vec<DirEntry>` and add `filter_query: String` (plus `filter_open: bool`) on `PaneState`.
- **Rationale**: Every loaded `DirEntry` lives in exactly one of `entries` (currently visible rows) or `stashed_entries` (either hidden dotfiles or entries excluded by `filter_query`). A single helper `repartition_entries(&mut self, show_hidden: bool)` moves items between `entries` and `stashed_entries` by value with zero `DirEntry` clones:
  - `EntryKind::Parent` (`..`) is always kept in `entries`.
  - A real entry stays in `entries` iff `(show_hidden || !fs::is_hidden_entry(entry))` and `(filter_lower.is_empty() || entry.name.to_lowercase().contains(&filter_lower))`.
  - Visible `entries` are then sorted with `fs::sort_entries(&mut self.entries, self.sort)`.
  - Selection preservation: if a previously selected real entry is still visible, keep it selected; otherwise, when `filter_query` is non-empty and at least one real entry matches, select the first matching real entry (index 1 if `..` is at 0, else 0) so the user immediately sees the top match highlighted and previewed; otherwise clamp cleanly.
  - Multi-selection: `selection_anchor` is restored by path and `prune_selection_to_visible()` drops any entries no longer visible.
  - Helper `unfiltered_item_count(&self, show_hidden: bool) -> usize` computes total non-hidden real items (`entries` + `stashed_entries` matching `show_hidden`) without allocating, powering `"N of M"` match counts in the UI.
- **Lifecycle**:
  - `begin_navigation` clears `filter_query`, sets `filter_open = false`, and clears `stashed_entries` (resetting cleanly on directory change, including Back/Forward).
  - `begin_refresh` / `apply_load_result` (when `fallback_index.is_some()`) preserves `filter_query` and `filter_open`, automatically filtering refreshed disk entries through the active query.
- **Alternatives considered**: Keeping a separate `all_entries` master vector and cloning matching rows into `entries` was rejected because it doubles `DirEntry` memory and allocates on every keystroke.

### 3. Per-pane owned `TextEdit` states for filter inputs
- **Choice**: Store `left_filter_edit: TextEdit` and `right_filter_edit: TextEdit` on `AppState` (with stable keys `"pane-left-filter-input"` and `"pane-right-filter-input"`) rather than a single shared `TextEdit`.
- **Rationale**: Because each pane can keep its own non-empty filter visible while the user switches to the opposite pane (e.g. filter left pane, `Tab` to right pane to choose destination, `Tab` back), giving each pane its own `TextEdit` guarantees `on_edit` always returns a valid mutable reference for either pane's rendered filter bar without ever clobbering the opposite pane's text.
- **Focus & shortcut behavior**:
  - `⌘F` (when `pending_conflict.is_none()`): cancels `path_jump`, `rename`, `new_folder`, and `type_ahead`; sets `active_pane.filter_open = true`; syncs that pane's `TextEdit` with `filter_query` and selects all (`anchor = 0`, `focus = len`); focuses that pane's filter input key.
  - While focused in filter `text_input`:
    - `on_input_change`: calls `update_filter_query(side, tx)` which applies the new query in memory, syncs scroll, and refreshes Quick Look if open.
    - `on_input_key`: handles `Key::Escape` (clears filter, closes bar, blurs), `Shift+Return` (blurs focus back to the filtered list without opening the selected entry), `Key::Down` / `Key::Up` (moves cursor in `side`, syncs scroll & Quick Look, returns `true`), `Tab` (switches active pane), and `⌘F` (selects all in filter input).
    - `on_submit` (`Return`): blurs focus and immediately activates (enters/opens) the selected entry in one keypress (clearing the filter when entering a directory, and safely blurring without ascending `..` when the active filter has zero matches).
  - Switching active pane (`Tab` or clicking opposite pane): blurs any focused filter input and closes `filter_open` on the departing pane *only if* its `filter_query` is empty; preserves non-empty filters.
  - `Esc` priority in `on_key_capture` (when no text input is focused):
    1. `pending_conflict` (modal banner)
    2. `preview` open → close Quick Look
    3. active pane has multi-selection → clear multi-selection
    4. active pane has `filter_open` or non-empty `filter_query` → clear quick filter & close filter bar
    5. `type_ahead`
  - Notice `on_key_capture` still returns `false` immediately when `tx.text_focused()` is `true`, so typing inside the filter input never triggers type-ahead or single-key file ops (`Space`, `Backspace`, etc.).

### 4. Keyboard & Menu Wiring
- **Shortcuts**:
  - `⌘[` → `go_back(self.active, tx)` (`is_bracket_key(&ev.key, tx.key_base(), '[')`)
  - `⌘]` → `go_forward(self.active, tx)` (`is_bracket_key(&ev.key, tx.key_base(), ']')`)
  - `⌘F` → `open_quick_filter(tx)` (`is_letter_key(&ev.key, tx.key_base(), 'f')`)
- **macOS Menu Bar** (`src/main.rs`):
  - `Go` → `Back` (`"cmd+["`), `Forward` (`"cmd+]"`)
  - `View` → `Filter…` (`"cmd+f"`) alongside existing `Toggle Hidden Files` (`"cmd+shift+."`)
  - All attached with `.key_equivalent(shortcut).keys_first()` matching Change 9's menu discipline (no duplicate standard items).

### 5. Compact UI Placement
- **Pane header (`pane_header`)**: Place compact `‹` and `›` buttons (20×20 pt, subtle radius, hover/press only when enabled, muted color when disabled, accessible `role("button")` + labels `"Go Back"` / `"Go Forward"`) immediately after the active dot and before the folder icon/path.
- **Inline quick filter bar (`quick_filter_bar`)**: Render beneath `column_headers` (and above `new_folder_bar` if both are momentarily requested, though opening `new_folder` keeps any non-empty filter applied while blurring filter focus) only when `pane.filter_open || !pane.filter_query.is_empty()`. Contains a search/filter glyph, single-line `text_input`, live match badge (`"{visible} of {total}"` or `"0 matches"`), and clickable clear (`×`) button.
- **Empty filtered state**: When `pane.load_state == Ready`, `pane.entries.is_empty()`, and `!pane.filter_query.is_empty()` (e.g. at `/` with zero matches), display `"No items match \"<query>\""` instead of `"Empty directory"`.

## Risks / Trade-offs

- **Risk**: `pane_header` path truncation on very narrow windows with two added buttons → **Mitigation**: Keep back/forward buttons compact (`20×20 pt` with `2 pt` gap = ~42 pt total) and keep the path label `.grow(1.0).min_w(0.0).truncate()`.
- **Risk**: Creating or renaming a file while a filter is active could produce a name that does not match the current filter → **Mitigation**: `apply_load_result` filters the refreshed directory consistently and places non-matching entries into `stashed_entries`; status notice confirms the operation (matching existing hidden-dotfile creation behavior).
- **Risk**: International keyboard layouts (e.g. macOS JIS) mapping `[` / `]` differently → **Mitigation**: Match both `tx.key_base()` and `Key::Command`/`Key::Text` in `is_bracket_key`, mirroring existing `is_period_key` handling.
