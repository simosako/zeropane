# Proposal

## Why

zeropane currently displays directory paths in three separate locations: a global top navigation bar mirroring the active pane's path, plus each pane's own header path. Eliminating the redundant top bar removes duplicate chrome, reclaims 36px of vertical file-listing space, and lets users click directly on either pane's path header to edit and jump to a path by keyboard.

## What Changes

- Remove the dedicated global top navigation bar (`top-bar`), including the duplicate active-pane path display and the `Left Pane` / `Right Pane` status badge (active pane focus remains clearly signaled by each pane's active indicator dot, brighter header styling, and accent selection highlight).
- Relocate the `Bookmarks` trigger button (icon + `Bookmarks` text) and the conditional `Hidden Off` indicator into the trailing right side of the unified window titlebar, while keeping the leading title and middle spacer draggable as the macOS window titlebar.
- Keep the on-demand Bookmarks popover (`⌘B` or clicking the titlebar button) anchored below the titlebar `Bookmarks` trigger.
- Make both left and right pane header path areas interactive: clicking either pane's path activates that pane (cancelling any open inline editor on the opposite pane) and turns that pane's path area into an inline keyboard path editor; `⌘L` and `⇧⌘G` open the same inline editor in the currently active pane's header.
- Keep each pane header's active indicator dot and Back/Forward (`‹` / `›`) buttons in place during inline path editing to avoid layout shift.
- Move the `[Return] Go   [Esc] Cancel` path-editing hint into the bottom status bar's shortcut hints region while path editing is active, and display path validation errors in the bottom status bar summary (matching the existing inline-rename error pattern) while highlighting the pane-header input border in error red.

## Capabilities

### New Capabilities

(none)

### Modified Capabilities

- `dual-pane-workspace`: Remove the separate top navigation bar and `Left Pane` / `Right Pane` badge; integrate the `Bookmarks` button and conditional `Hidden Off` indicator into the unified window titlebar; switch the bottom status bar hints to `[Return] Go   [Esc] Cancel` and surface path-jump validation errors in the status summary during inline path editing.
- `directory-browsing`: Make each pane header's path clickable to start inline keyboard path editing directly inside that pane's header (for both pointer clicks and `⇧⌘G` / `⌘L`), with hints and validation errors shown in the bottom status bar rather than inside the narrower pane header.

## Impact

- `src/ui.rs`: Remove `top_bar`, integrate `bookmarks-trigger` and `hidden-files-indicator` into `titlebar`, add clickable path & inline editor rendering to `pane_header`, and make `status_bar` display contextual hints and validation errors while `path_jump` is active.
- `src/app.rs`: Add `open_path_jump_for(side, tx)` (activating `side` first when clicking an inactive pane's path) alongside `open_path_jump(tx)`, and ensure status-bar error reporting aligns with inline rename.
- `src/theme.rs`: Remove unused `TOOLBAR_HEIGHT` constant (if no longer referenced).
- `src/main.rs` & tests: Verify headless scenes (`path-jump`, bookmarks, default layout) and update UI/unit tests targeting the removed `top-bar` / `active-pane-badge` / `path-jump-hints` / `path-jump-error` element keys.
- Zero new crate dependencies and zero added idle CPU/GPU cost (fewer persistent chrome nodes per frame).
