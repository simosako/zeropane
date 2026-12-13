# Proposal: bookmarks-popover-and-state-persistence

## Why

Everyday file management constantly revisits the same macOS folders (Home, Desktop, Documents, Downloads, Applications, `/Volumes`, and user-chosen project directories), and users expect their dual-pane workspace (last opened directories, hidden-files preference, per-pane sort order, window size, and saved bookmarks) to survive across launches. Adding a permanent sidebar would consume horizontal space in a dual-pane layout and complicate zeropane's minimal dark UI, so an on-demand popover anchored to the top bar paired with lightweight zero-dependency atomic persistence delivers instant keyboard-first access while keeping memory, dependencies, and idle CPU/GPU overhead near zero.

## What Changes

- **On-demand Bookmarks Popover (`⌘B` / top-bar trigger)**:
  - Add a compact `Bookmarks` trigger button in the top bar that opens a dark floating popover overlay (using Rune's native `El::anchored_fit` and `El::anchored_backdrop`) without adding any permanent sidebar.
  - Organize the popover into two clear sections:
    - **Quick Access**: built-in macOS locations (`Home`, `Desktop`, `Documents`, `Downloads`, `Applications`, `/Volumes`).
    - **Bookmarks**: user-saved directories toggled via `⌘D` for the active pane (or via the popover's toggle button), each with a direct remove (`×`) action.
  - Support full keyboard navigation inside the popover: `↑`/`↓` selection, `Return` to jump the active pane and close, `1`–`9` instant digit jump for the first nine entries, `Backspace`/`Delete` to remove a highlighted user bookmark, and `Esc` or clicking outside to dismiss cleanly.
- **macOS Finder-standard Quick Access shortcuts & `Go` menu actions**:
  - Add direct navigation shortcuts: `⇧⌘H` (Home), `⇧⌘D` (Desktop), `⇧⌘O` (Documents), `⌥⌘L` (Downloads), and `⇧⌘A` (Applications), plus `⌘B` (Bookmarks popover) and `⌘D` (Toggle Bookmark).
  - Expose these entries cleanly in the macOS `Go` menu alongside existing `Back` (`⌘[`) and `Forward` (`⌘]`) items using `.key_equivalent(...).keys_first()` without duplicating standard menus.
- **Lightweight atomic state persistence (`src/state_store.rs`)**:
  - Persist bookmarks and lightweight session/preference state (`left_dir`, `right_dir`, `show_hidden`, `left_sort`, `right_sort`, `window_size`, `bookmarks`) in a tiny, zero-dependency, human-readable file at `~/Library/Application Support/zeropane/state.conf`.
  - Write atomically via sibling temp file + rename on bookmark/preference changes and on `App::on_close` / `App::on_quit` (recording window size passively via `App::on_window_geometry` with zero extra redraws).
  - Restore saved state gracefully on startup with automatic fallback to defaults when the file is missing/corrupted or a previously saved directory no longer exists, and bypass persistence completely during headless scenes/snapshots and unit tests.

## Capabilities

### New Capabilities
- *(none — extends existing `directory-browsing` and `dual-pane-workspace` specs)*

### Modified Capabilities
- `directory-browsing`: Add Quick Access jump shortcuts, user bookmark management (`⌘D`), popover keyboard/pointer navigation, and lightweight atomic persistence of bookmarks, session directories, hidden-files setting, per-pane sort state, and window size.
- `dual-pane-workspace`: Add the compact top-bar Bookmarks trigger button, on-demand anchored dark popover overlay with outside-click backdrop dismissal, and macOS `Go` menu shortcuts for Bookmarks and Quick Access locations.

## Impact

- **Dependencies**: Zero new crates (`Cargo.toml` unchanged; pure `std` serialization and atomic file I/O under `#![forbid(unsafe_code)]`).
- **Modules**:
  - New `src/state_store.rs`: pure-`std` config schema (`version=1`), escaping/parsing, atomic write-and-rename, and macOS Application Support path resolution.
  - `src/app.rs`: `BookmarkEntry`, `QuickAccessKind`, `BookmarksPopoverState`, `AppState` bookmark/popover/Quick-Access/window-size methods, persistence hooks, and `on_key_capture` shortcuts.
  - `src/ui.rs`: top-bar Bookmarks trigger button, `El::anchored_backdrop` + `El::anchored_fit` popover overlay with Quick Access & Bookmarks sections, digit badges (`1`–`9`), footer toggle, and per-bookmark remove button.
  - `src/main.rs`: startup state load (applying saved window size before `AppSpec` creation, bypassed for headless CLI tooling), `Go` menu items, `on_window_geometry`, `on_close`, `on_quit`, and a deterministic `bookmarks-popover` headless scene.
  - `README.md`: document Bookmarks popover, Quick Access shortcuts, and state persistence.
- **Performance**: Zero background timers, zero polling, `at-rest frames 0` both with popover closed and open, and no disk writes during normal folder browsing or window drag resizes.
