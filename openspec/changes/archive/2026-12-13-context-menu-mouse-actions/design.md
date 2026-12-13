# Design

## Context

`zeropane` supports keyboard and modifier-click single/multi-selection (`PaneState::is_row_selected`, `PaneState::action_targets`) and off-thread file operations (`src/app.rs`, `src/ops.rs`). Inspecting Rune's macOS implementation (`../rune/crates/rune/src/popup_menu/` and `examples/electron-port/`) shows that:
- `El::system_context_menu` is an iOS-only `UIContextMenuInteraction` hook;
- **macOS native `NSMenu` context menus** are implemented via `El::on_secondary_press` paired with `Tx::popup_menu(menu, press, callback)`, which handles right-click, macOS `⌃+Click`, and keyboard context menu triggers (`Shift+F10` / Menu key), renders native dark macOS `NSMenu` with submenus (`PopupMenu::submenu`), checkmarks (`PopupItem::checked`), destructive styling (`PopupItem::destructive`), disabled items (`PopupItem::enabled`), and native shortcut glyphs (`PopupItem::key_equivalent`), and is directly headless-testable via `Runtime::secondary_down` / `secondary_up`, `Runtime::popup_menu()`, and `Runtime::resolve_popup(...)`.

See `proposal.md` for motivation and the delta specs for behavioral requirements.

## Goals / Non-Goals

**Goals:**
- Deliver native macOS `NSMenu` context menus for single entries, multi-selections, synthetic `..` rows, and pane empty backgrounds using Rune's existing `on_secondary_press` + `Tx::popup_menu` API.
- Reuse every existing `AppState` action method (`activate_selected`, `toggle_preview`, `start_rename`, `trigger_cross_pane_transfer`, `copy_selected_to_clipboard`, `paste_from_clipboard`, `trigger_trash_selected`, `start_new_folder`, `refresh_active_pane`, `toggle_show_hidden`, `toggle_sort_column`) so keyboard and mouse paths share one source of truth.
- Maintain zero new dependencies, `#![forbid(unsafe_code)]`, zero background clipboard polling, and zero idle redraws.

**Non-Goals:**
- Custom GPU-drawn fake context menu overlays (native `NSMenu` looks and behaves natively on macOS and costs zero idle memory).
- Finder Services / Quick Actions / "Open With…" app enumeration (deferred to post-v0.2.0 backlog).
- Context menus on top-bar headers or inside the Quick Look preview pane.

## Decisions

### 1. Native `NSMenu` via `El::on_secondary_press` + `Tx::popup_menu`
- **Decision**: Attach `.on_secondary_press(...)` to two places in `src/ui.rs`:
  1. `entry_row` (omitted when `is_renaming` is true so `text_input` keeps Rune's built-in text editing menu).
  2. `virtual_entry_list` (the scrollable pane body `col().key(side.scroll_key())`), which catches right-clicks on empty space below entries or inside an empty directory.
- **Hit-testing**: Rune dispatches `on_secondary_press` to the innermost element with a handler, so right-clicking a row triggers ONLY `entry_row`'s handler and never bubbles into the pane background handler.
- **Alternative considered**: `El::system_context_menu` (rejected because Rune's implementation is iOS-only `UIContextMenuInteraction` and does not open macOS `NSMenu`).

### 2. Finder-Familiar Selection Rules on Right-Click
- **Decision**: In `AppState::open_row_context_menu(side, index, press, tx)`:
  1. Cancel transient input modes (`clear_type_ahead`, `cancel_path_jump`, `cancel_rename`, `cancel_new_folder`) and clear `last_click`.
  2. Activate `side` (`set_active_pane(side)`).
  3. Inspect `self.pane(side)`:
     - If `entry.kind == EntryKind::Parent`: call `select_index(index)` (clearing any multi-selection) and present the minimal parent menu (`Open Parent Folder`, `New Folder…`, `Refresh`).
     - Else if the pane has multi-selection (`action_targets().len() >= 2`) AND `self.pane(side).is_multi_selected(index)`: preserve the multi-selection intact and present the batch menu (`Copy N Items to Opposite Pane`, `Move N Items to Opposite Pane`, `Copy N Items`, `Move N Items to Trash`, `Clear Selection`).
     - Else (unselected row or single-item mode): call `select_index(index)`, sync Quick Look if open, and present the single-entry menu (`Open`, `Quick Look` / `Close Quick Look`, `Rename`, `Copy to Opposite Pane`, `Move to Opposite Pane`, `Copy`, `Move to Trash`).
- **Rationale**: Matches macOS Finder muscle memory—right-clicking inside a multi-selection never destroys the selection, whereas right-clicking an unrelated row immediately retargets selection to that row.

### 3. On-Demand Clipboard Inspection for Pane Background Menu
- **Decision**: In `AppState::open_pane_context_menu(side, press, tx)`:
  1. Cancel transient editors and activate `side`.
  2. Call `tx.read_clipboard(move |state, content, tx| { ... })` once on demand to inspect `content.files().len()`.
  3. Inside the callback (which delivers on the next frame tick with sub-millisecond latency on macOS and works deterministically with `rt.use_clipboard` in headless tests), build the pane `PopupMenu` with `Paste Item(s)` and `Move Item(s) Here` enabled iff `clipboard_file_count > 0 && can_mutate && !is_error_pane`, and call `tx.popup_menu(menu, press, ...)`.
- **Alternative considered**: Always enabling Paste without checking clipboard (simpler, but gives weaker macOS UX than Finder's enabled/disabled Paste with item count); polling clipboard on a timer (rejected because it violates zero idle CPU).

### 4. Sort By Submenu & Explicit Sort Direction Helper
- **Decision**: Add `AppState::set_pane_sort(&mut self, side: PaneSide, sort: SortSpec, tx: &mut Tx)` alongside existing `toggle_sort_column` so selecting `Name`, `Size`, `Date Modified`, `Ascending`, or `Descending` inside the native `Sort By` submenu sets the exact column or direction cleanly, updates Quick Look/scroll, and posts a concise status notice.
- **Menu structure**:
  - `Name`, `Size`, `Date Modified` (checked on active column; clicking switches to that column with its default direction or keeps direction if already active).
  - Separator
  - `Ascending`, `Descending` (checked on active direction; clicking updates direction while preserving active column).

### 5. Action IDs & Guard Matrix
- **Decision**: Use stable kebab-case `PopupItem` IDs (`"open"`, `"open-parent"`, `"quick-look"`, `"rename"`, `"copy-opposite"`, `"move-opposite"`, `"copy-clipboard"`, `"trash"`, `"clear-selection"`, `"new-folder"`, `"paste-copy"`, `"paste-move"`, `"refresh"`, `"toggle-hidden"`, `"sort-name"`, `"sort-size"`, `"sort-modified"`, `"sort-asc"`, `"sort-desc"`).
- Compute `let can_mutate = self.active_op.is_none() && self.pending_conflict.is_none();` and `let readable = !matches!(self.pane(side).load_state, PaneLoadState::Error(_));` to set `.enabled(...)` cleanly on every action item.
- Attach native shortcut labels (`PopupItem::key_equivalent(shortcut)`) via a small helper parsing Rune `Shortcut` strings (`"cmd+c"`, `"cmd+v"`, `"alt+cmd+v"`, `"cmd+backspace"`, `"cmd+shift+n"`, `"cmd+r"`, `"cmd+shift+."`, `"f2"`, `"f5"`, `"f6"`), and mark Trash items `.destructive(true)`.

## Risks / Trade-offs

- **[Pane empty-area click inside a scrollable full list]** → When a directory has more rows than fit in the viewport, rows fill the entire scroll container so empty space below rows is unreachable without scrolling to the bottom (or right-clicking a row / `..`). This matches macOS Finder's list view behavior, and keyboard shortcuts (`⇧⌘N`, `⌘V`, `⌘R`, `⇧⌘.`, `⌃⌘1-3`) plus the menu bar remain accessible at all times.
- **[Clipboard change between menu open and Paste click]** → When the user clicks `Paste` or `Move Items Here`, invoke `self.paste_from_clipboard(kind, tx)` rather than capturing stale file paths from when the menu opened, ensuring the freshest clipboard contents are always used.
- **[Headless snapshot vs. native `NSMenu` rendering]** → macOS `NSMenu` is rendered by AppKit outside Rune's offscreen surface, so headless visual `--snap` cannot capture open OS popups. Verify all context menu menus, item enablement/check/destructive states, and action execution thoroughly via Rune's headless `Runtime::secondary_down`/`secondary_up`, `Runtime::popup_menu()`, and `Runtime::resolve_popup(...)` tests.
