# Proposal

## Why

On macOS, Finder allows users to right-click its Dock icon to jump directly into favorite folders even when no Finder window is currently open. Adding a native macOS Dock bookmarks menu to zeropane—combined with macOS-standard window-closed standby—lets users keep zeropane accessible in the Dock at minimal resource cost and open any Quick Access or user-bookmarked directory directly into the left pane with a single click.

## What Changes

- Populate the native macOS Dock right-click menu (`applicationDockMenu:` via Rune's `MenuItem::dock()` and `AppHandle::set_menu`) with both built-in macOS Quick Access directories (`Home`, `Desktop`, `Documents`, `Downloads`, `Applications`, `Volumes` when present on disk) and all user-registered bookmarks, separated cleanly when user bookmarks exist.
- Synchronize the Dock menu automatically on startup and whenever user bookmarks are added or removed (`⌘D` or Bookmarks popover removal), disambiguating duplicate folder display names with home-abbreviated paths (`~/...`).
- Handle Dock bookmark selection by bringing the zeropane window to the front (restoring if minimized or reopening if closed), activating the left pane, and navigating the left pane to the selected directory while leaving the right pane untouched and safely deferring navigation during an active file transfer or conflict prompt.
- Enable macOS-standard window-closed standby (`App::keep_running` + `App::release_gpu_when_closed`) so closing the window (`⌘W` / red close button) stops FSEvents watching, flushes persisted state, and releases GPU resources while keeping zeropane responsive in the Dock for instant reopening via Dock right-click bookmarks, Dock icon click (`on_reopen`), or `File -> New Window` (`⌘N`); quitting remains explicit via `⌘Q` or Dock Quit.

## Capabilities

### New Capabilities

### Modified Capabilities
- `dual-pane-workspace`: Add native macOS Dock bookmarks menu integration (Quick Access + user bookmarks opening into the left pane) and macOS window-closed standby lifecycle (`keep_running` with GPU release, FSEvents pause/resume, `on_reopen`, and `File -> New Window`).

## Impact

- Affected code: `src/main.rs` (shared native menu builder for menu bar + Dock items, `keep_running()`, `release_gpu_when_closed()`, `on_reopen`, `File -> New Window`), `src/app.rs` (Dock bookmark open handler targeting `PaneSide::Left`, window closed/reopened watcher/refresh coordination, dynamic menu re-sync hook on bookmark changes).
- External dependencies: None (`Cargo.toml` unchanged; uses existing Rune native menu and app lifecycle APIs with `#![forbid(unsafe_code)]` preserved).
- Platform scope: macOS only; zero background polling timers and zero GPU residency while idling with the window closed.
