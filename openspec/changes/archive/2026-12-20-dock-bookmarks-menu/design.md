# Design

## Context

See `proposal.md` for motivation and scope.

Currently, zeropane configures all custom macOS menu items (`About zeropane`, `File`, `View`, `Go`) once at startup in `src/main.rs` via `App::menu_item`, and exits the process whenever its window is closed (`on_close` stops `DirWatcher` and flushes `state.conf`). User bookmarks and macOS Quick Access items live in `AppState` (`src/app.rs`), persisted in `~/Library/Application Support/zeropane/state.conf`.

Rune (pinned at `cfb58d28f7ac4e3633835bc3104ff0ae0c290b81`) already provides safe, `#![forbid(unsafe_code)]`-compatible macOS APIs needed for this feature:
- `MenuItem::dock()` installs `applicationDockMenu:` on winit's `NSApplicationDelegate` without replacing the delegate.
- `MenuItem::with_action(...)` allows closures capturing per-bookmark `PathBuf` targets.
- `AppHandle::set_menu(...)` atomically replaces the app's custom menu snapshot (both menu bar and Dock items) and wakes the event loop.
- `App::keep_running()`, `App::release_gpu_when_closed()`, `App::on_reopen(...)`, and `AppHandle::open()` manage macOS window-closed standby and restoration.

## Goals / Non-Goals

**Goals:**
- Expose Quick Access and user bookmarks in the macOS Dock right-click menu with zero `unsafe` code and zero new Cargo dependencies.
- Keep menu bar items and Dock items defined in a single deterministic builder so dynamic updates via `AppHandle::set_menu` never drift from startup menus.
- Ensure standby mode (window closed) consumes near-zero resources: no GPU residency (`release_gpu_when_closed`), no FSEvents worker (`stop_directory_watcher`), and zero redraws.
- Keep headless CLI runs (`--snap`, `--tree`, `--script`) and unit tests completely deterministic and unaffected by live AppKit side effects.

**Non-Goals:**
- Showing custom Dock items while the zeropane process is completely terminated (`⌘Q`). macOS only queries `applicationDockMenu:` on running processes.
- Multi-window management (opening a second simultaneous dual-pane window). Dock bookmark picks reuse and focus zeropane's single dual-pane workspace window.
- Adding a background login item or launch agent daemon.

## Decisions

### 1. Single shared native menu builder (`build_native_menu_items`)
- **Decision**: Move menu construction into a dedicated helper (e.g., `pub fn build_native_menu_items(home_dir: Option<&Path>, bookmarks: &[PathBuf]) -> Vec<MenuItem<AppState>>` in a small `src/menu.rs` module or `src/app.rs` helper) that produces all custom menu bar items (`About zeropane`, `File` including `New Window` `⌘N` and `New Folder`, `View`, `Go`) plus the `.dock()` items (Quick Access + optional separator + user bookmarks).
- **Rationale**: `AppHandle::set_menu` replaces *all* custom menu items on the app. A single builder guarantees startup registration (`for item in items { app = app.menu_item(item); }`) and runtime bookmark updates (`handle.set_menu(items)`) always produce an identical, validated menu tree with zero missing menu bar actions.
- **Alternative considered**: Using `rune::set_jump_list` (`JumpList`) + `App::on_open_url`. Rejected because `JumpList` routes clicks through synthetic URL strings (`on_open_url`), requires encoding/decoding filesystem paths into URLs, and only works when no `MenuItem::dock()` items exist; `MenuItem::with_action(...).dock()` directly invokes typed `AppState` methods with `PathBuf` closures and supports headless `MenuGuard` unit testing.

### 2. Unique Dock item IDs and duplicate-title disambiguation
- **Decision**:
  - Assign deterministic unique IDs across the entire menu snapshot: `"dock-qa-home"`, `"dock-qa-desktop"`, `"dock-qa-documents"`, `"dock-qa-downloads"`, `"dock-qa-applications"`, `"dock-qa-volumes"`, and `"dock-bookmark-0"`, `"dock-bookmark-1"`, …
  - Compute each Dock entry's base title (`kind.label()` for Quick Access; `fs::dir_title(path)` for user bookmarks). If two or more entries in the Dock menu share the same base title (case-insensitive comparison on macOS), display `fs::abbreviate_home(path, home_dir)` for the colliding user bookmark(s) (or all colliding entries where helpful, keeping Quick Access names clean and disambiguating user bookmarks that collide with Quick Access or each other).
- **Rationale**: Rune's `native_menu::validate` rejects duplicate item IDs across the whole snapshot. Disambiguating colliding folder names (for example `~/work/docs` and `~/personal/docs`, or a user bookmark named `Desktop`) makes Dock selection unambiguous without cluttering non-colliding entries.

### 3. Dock bookmark action semantics (`open_dock_bookmark`)
- **Decision**: Add `AppState::open_dock_bookmark(&mut self, path: PathBuf, tx: &mut Tx) -> bool`:
  1. If the window is currently in closed standby (`self.window_closed`), mark it open, restart FSEvents watching (`ensure_directory_watcher` + `sync_directory_watcher`), and quietly refresh the right pane so external filesystem changes are visible when reopened.
  2. Call `handle.open()` (when `app_handle` is present) to show/recreate the window if closed, unminimize if minimized, and activate the app in front.
  3. If `self.active_op.is_some() || self.pending_conflict.is_some()`, do not mutate pane state; if `pending_conflict.is_none()`, set a concise `status_notice` (e.g., `"File operation in progress"`) and return `false`.
  4. Otherwise clear transient overlays/editors (`bookmarks_popover`, `type_ahead`, `path_jump`, `rename`, `new_folder`, empty filter bar on left pane, and close `preview` if it is currently displayed on `PaneSide::Left` so the newly opened left pane is immediately visible; also call `tx.blur()`).
  5. Validate `path.is_dir()`. If missing/unreadable as a directory, set `status_notice = Some(format!("Folder not found: {}", fs::abbreviate_home(&path, self.home_dir.as_deref())))` and return `false`.
  6. Set `self.active = PaneSide::Left` and call `self.navigate_pane(PaneSide::Left, path, None)`. Call `tx.instant()`.
- **Rationale**: Matches user expectation ("click bookmark -> open/bring zeropane to front with that folder in the left pane"), preserves right pane context for dual-pane copy/move workflows, and stays consistent with existing `jump_quick_access` safety guards.

### 4. Window-closed standby lifecycle (`keep_running` + `release_gpu_when_closed` + `on_reopen`)
- **Decision**:
  - Track `window_closed: bool` on `AppState` (default `false`).
  - Configure `App` with `.keep_running().release_gpu_when_closed()` (only for interactive runs, or unconditionally since headless `--snap`/`--tree` ignores window requests and exits automatically after rendering).
  - In `on_close`: set `state.window_closed = true`, call `state.stop_directory_watcher()`, and `state.flush_persisted_state()`.
  - In `on_reopen`: when `state.window_closed` is true (or `!has_visible_windows`), call `state.handle_window_reopen(tx)` which clears `window_closed`, restarts `DirWatcher`, and quietly refreshes both panes; return `false` so Rune's built-in macOS reopen handler restores/activates the window.
  - Add `File -> New Window` (`⌘N`, `keys_first`) calling `state.reopen_window(tx)` which restores watching/refreshes if closed and calls `handle.open()`.
  - Keep `on_quit` stopping `DirWatcher` and flushing persisted state before process termination.
- **Rationale**: Stopping FSEvents and releasing the GPU device on window close eliminates background thread/GPU overhead while preserving instant Dock menu responsiveness. Refreshing on reopen ensures panes never display stale directory listings after being closed for hours.

### 5. Dynamic menu synchronization trigger
- **Decision**: Add `AppState::sync_native_menus(&self)` which, when `self.app_handle` is `Some(ref handle)`, builds the latest `Vec<MenuItem<AppState>>` and calls `let _ = handle.set_menu(items);`. Invoke `sync_native_menus()` at the end of `toggle_bookmark_active` (on add/remove) and `remove_bookmark_at` (on remove).
- **Rationale**: Event-driven updates happen only on explicit user bookmark edits—zero polling, zero frame overhead, and headless/unit tests with `app_handle: None` remain completely pure and fast.

## Risks / Trade-offs

- **Risk**: `release_gpu_when_closed()` destroys the Metal renderer on window close, so reopening after a close incurs a one-time renderer recreation (~tens of ms). → **Mitigation**: Acceptable trade-off to keep idle memory footprint minimal; CPU-side `ImageCache` entries survive recreation and re-upload cleanly if Quick Look is active.
- **Risk**: If a user expects closing the window (`⌘W`) to terminate the process, they might notice the Dock indicator dot remaining until `⌘Q`. → **Mitigation**: Standard macOS native app behavior (identical to Finder, Safari, Terminal, TextEdit) and directly enables the requested Dock right-click workflow even when no window is open.
- **Risk**: `AppHandle::set_menu` fails validation if any menu item ID collides across menu bar and Dock entries. → **Mitigation**: Namespace all Dock IDs with `dock-qa-*` and `dock-bookmark-*`, and cover the full `build_native_menu_items` snapshot with unit tests (including duplicate bookmark basenames, max bookmark counts, and zero bookmarks).
- **Risk**: In `File -> New Window` (`⌘N`), `⌘N` should not hijack text editing if a text input ever wants it, though `⌘N` isn't a text-editing key. → **Mitigation**: Mark it `.keys_first()` like other custom menu items so Rune's standard key dispatch stays consistent.
