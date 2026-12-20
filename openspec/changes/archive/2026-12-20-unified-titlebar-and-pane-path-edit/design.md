# Design

## Context

See [proposal.md](proposal.md) for motivation. Today `src/ui.rs` stacks four vertical bands: `titlebar` (`34px`, containing only the traffic-light inset and the `zeropane` window title across a `.window_drag()` row), `top_bar` (`36px`, containing the active pane path / inline path-jump input, `Bookmarks` trigger, conditional `Hidden Off` pill, and `Left Pane`/`Right Pane` badge), `dual_panes` (each with a `34px` `pane_header` displaying active dot, `< >` history buttons, folder icon, and read-only path label), and `status_bar` (`28px`).

The bookmarks popover (`bookmarks_popover_card`) and its click-outside backdrop (`bookmarks_backdrop`) are anchored to element key `"bookmarks-trigger"` via Rune's `.anchored_fit` / `.anchored_backdrop`. Inline rename (`F2`) already surfaces validation errors in `status-summary` colored with `p.error_text`.

## Goals / Non-Goals

**Goals:**
- Eliminate the redundant `36px` `top_bar` row and `active-pane-badge` without regressing bookmark discoverability, hidden-files visibility feedback, window dragging, or idle zero-redraw discipline.
- Support clicking either the active or inactive pane's path header to immediately edit that pane's path inline, alongside `⌘L` / `⇧⌘G`.
- Preserve full horizontal space for typing long paths inside a half-width pane header by routing hints and validation errors to the bottom status bar.
- Maintain Rune headless snapshot/tree/click test coverage across default, hidden-files-off, bookmarks-popover, and path-jump states.

**Non-Goals:**
- Changing the Bookmarks popover internal layout, keyboard shortcuts (`⌘B`, `⌘D`, `1`–`9`), macOS `Go` menu, or macOS Dock bookmarks menu.
- Adding breadcrumb segments, path autocomplete popups, or new keyboard shortcuts.
- Changing Quick Look `preview_header` layout.

## Decisions

### 1. Unified Titlebar Layout with Separated Drag Region
- **Choice**: Split `titlebar(p, state, insets, hair)` into two children inside the `34px` header row:
  1. A leading flexible drag region (`row().key("titlebar-drag").grow(1.0).min_w(0.0).h_full().center_y().window_drag()`) containing the `zeropane` title text.
  2. A non-draggable trailing row (`row().key("titlebar-trailing").center_y().gap(8.0)`) holding the conditional `hidden-files-indicator` (`Hidden Off`, visible only when `!state.show_hidden`) followed by `bookmarks-trigger` (bookmark icon + `Bookmarks` text).
- **Rationale**: Keeping `.window_drag()` off the trailing buttons prevents macOS titlebar drag hit-testing from intercepting pointer clicks on `Bookmarks` and `Hidden Off`. Preserving the exact `"bookmarks-trigger"` key allows `bookmarks_popover_card` (`.anchored_fit("bookmarks-trigger", Side::Bottom, Align::End, 6.0)`) and `bookmarks_backdrop` to anchor cleanly below the titlebar button with zero positioning hacks.
- **Alternatives considered**:
  - Per-pane bookmark icon buttons in `pane_header`: narrows path space in both headers and leaves `Hidden Off` without a natural home.
  - Menu/shortcut-only bookmarks with no window button: reduces discoverability for pointer users and loses at-a-glance bookmarked state.
  - Moving buttons to `status_bar`: crowds the already dense shortcut hints and forces an awkward upward popover.

### 2. Per-Pane Clickable Path Header and Inline Path Editor
- **Choice**: In `pane_header`, keep the `6px` active indicator dot and `< >` Back/Forward buttons fixed on the left in both normal and editing states. Replace the right side of the header based on `state.path_jump.as_ref().filter(|j| j.target_pane == side)`:
  - **Display mode**: Wrap the folder icon and truncated path text in an interactive `row()` keyed `"pane-left-path"` / `"pane-right-path"` (`role("button")`, `h(26.0)`, `px(6.0)`, `radius(5.0)`, `.hover_fill(p.row_hover)`, `.grow(1.0).min_w(0.0)`) whose `.on_press` invokes `s.open_path_jump_for(side, tx)`.
  - **Edit mode**: Render `pane_path_jump(p, state, jump)` (`key("path-jump-bar")`, `h(26.0)`, `px(6.0)`, `radius(5.0)`, `fill(p.pane_bg)`, `border(1.0, active_accent | error_border)`) containing only the folder icon and `text_input(&state.path_jump_edit, theme::FONT_LABEL)` keyed `PATH_JUMP_INPUT_KEY`.
- **Rationale**: Keeping the dot and `< >` buttons in place prevents horizontal jitter when entering/exiting edit mode while still leaving ample width for path editing. Omitting inline hint/error text inside `path-jump-bar` ensures half-width pane headers remain comfortable for long paths.
- **Alternatives considered**:
  - Hiding `< >` buttons during edit mode: gains ~42px but causes visible layout jump on click and `Escape`.

### 3. Single-Click Activation on Inactive Pane Path
- **Choice**: Add `AppState::open_path_jump_for(&mut self, side: PaneSide, tx: &mut Tx)`:
  1. Return early if `self.pending_conflict.is_some()`.
  2. Call `self.set_active_pane(side)` first so clicking the inactive pane's path switches focus, clears any opposite-pane inline editor (including an active `path_jump` on the other side), and clears stale type-ahead state.
  3. Close bookmarks popover / cancel rename / cancel new folder / close empty filter bar, then initialize `path_jump_edit` and `path_jump` with `target_pane: side` and focus `PATH_JUMP_INPUT_KEY`.
  - `open_path_jump(&mut self, tx: &mut Tx)` delegates to `open_path_jump_for(self.active, tx)`.
- **Rationale**: Clicking either path header always behaves in one step ("edit this pane's path"). Additionally, because `set_active_pane(side)` is a no-op when `self.active == side`, any outer `pane_header` or `pane_shell` `on_press` handler firing during event bubbling will not cancel the freshly opened `path_jump`.

### 4. Contextual Bottom Status Bar Hints and Validation Errors
- **Choice**:
  - Add `pub const PATH_JUMP_STATUS_HINTS: &str = "[Return] Go   [Esc] Cancel";`.
  - In `status_bar`, render `PATH_JUMP_STATUS_HINTS` in `status-shortcuts` when `state.path_jump.is_some()`, and `STATUS_SHORTCUT_HINTS` otherwise.
  - In `format_status_summary`, check `state.path_jump.as_ref().and_then(|j| j.error.as_deref())` before normal directory counts (matching transient notices and inline-rename errors) and color `status-summary` with `p.error_text` when either `state.rename` or `state.path_jump` has `error.is_some()`.
- **Rationale**: Consistent with the existing inline rename error flow, keeps `status-bar` height unchanged (`28px`), and provides full-width room for both the error message on the left and the `[Return] Go   [Esc] Cancel` hints on the right.

### 5. Cleanup of Obsolete Top-Bar Chrome
- **Choice**: Remove `top_bar`, `top_bar_path_jump`, `active-pane-badge`, and `theme::TOOLBAR_HEIGHT` once unused. Verify `scene_path_jump` in `src/main.rs` works cleanly with the new pane-header editor and status-bar hints.

## Risks / Trade-offs

- **Window drag vs titlebar button clicks on macOS** → Mitigate by attaching `.window_drag()` exclusively to `titlebar-drag` (never to the outer container wrapping `titlebar-trailing`), and verify clicks on `bookmarks-trigger` and `hidden-files-indicator` via headless UI tests plus visual `--snap` inspection.
- **Event bubbling on nested `on_press` in `pane_header`** → Mitigate via idempotent `set_active_pane(side)` in `open_path_jump_for` and explicit headless click tests verifying clicking the inactive pane's `pane-right-path` both activates the right pane and keeps `path_jump` open and focused.
- **Path-jump validation error visibility vs `status_notice`** → Check `path_jump.error` with priority in `format_status_summary` so a stale `status_notice` cannot hide an active validation error.
- **Narrow window widths** → `titlebar-drag` uses `.grow(1.0).min_w(0.0)` with truncated title text so trailing controls remain clickable without clipping; `path-jump-bar` has no inline suffix text so the path input retains maximum width.
