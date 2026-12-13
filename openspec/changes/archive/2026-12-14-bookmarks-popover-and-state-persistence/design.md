# Design: bookmarks-popover-and-state-persistence

## Context

See `proposal.md` for motivation and scope. Currently:
- `src/main.rs` creates `AppSpec::new("zeropane", DEFAULT_WINDOW_SIZE, fallback_state, ui::view)`, configures `App::new(spec)` with macOS menus (`File`, `View`, `Go`), calls `AppState::new(fs::default_start_dir(), fs::home_dir(), Some(handle))` in `app.init(...)`, and triggers initial directory loads in `on_ready`.
- `src/ui.rs` renders `view` as a vertical `col()` (`titlebar`, `top_bar`, `dual_panes`, optional `conflict_banner`, `status_bar`). `top_bar` already contains `top-bar-path` on the left and `top-bar-trailing` (`hidden-files-indicator` when hidden + `active-pane-badge`) on the right.
- Rune (`../rune`) provides:
  - `El::anchored_fit(anchor_key, Side::Bottom, Align::End, gap)` for out-of-flow floating popovers clamped inside window bounds without clipping ancestors.
  - `El::anchored_backdrop(anchor_key)` for a full-window outside-click dismiss scrim layered below the popover and above the main workspace.
  - `App::on_window_geometry(|state, geom, _tx| -> bool)` for passively observing logical window size (`physical_size / scale_factor`) with zero extra redraws when returning `false`.
  - `App::on_close` and `App::on_quit` for flushing session state synchronously on exit.

Constraints: macOS-only, `#![forbid(unsafe_code)]`, zero new crates in `Cargo.toml`, zero background polling timers, and `at-rest frames 0` at idle (including while the popover is open).

## Goals / Non-Goals

**Goals:**
- Provide instant keyboard-first (`⌘B`, `↑`/`↓`, `Return`, `1`–`9`, `Backspace`, `Esc`) and mouse-friendly access to macOS Quick Access locations and user-saved Bookmarks via an on-demand dark popover anchored to the top bar.
- Provide macOS Finder-standard Quick Access shortcuts (`⇧⌘H`, `⇧⌘D`, `⇧⌘O`, `⌥⌘L`, `⇧⌘A`) and bookmark toggling (`⌘D`) both via capture-phase keyboard shortcuts and the macOS `Go` menu.
- Persist bookmarks, last left/right directories, hidden-files visibility, per-pane sort settings, and window size atomically in `~/Library/Application Support/zeropane/state.conf` using pure `std` Rust with graceful fallback when saved paths no longer exist or the file is absent/corrupt.

**Non-Goals:**
- Permanent left sidebar or split-tree navigation panel (explicitly rejected by user in favor of an on-demand popover).
- Custom bookmark renaming, drag-to-reorder bookmarks, or nested bookmark folders (keep the data model and popover minimal and fast).
- Persisting per-pane back/forward history stacks or open Quick Look state across launches.

## Decisions

### 1. Zero-dependency line-oriented persistence in `src/state_store.rs`
- **Choice**: Implement a small, self-contained `src/state_store.rs` module using only `std` (`std::fs`, `std::io`, `std::path`) storing `~/Library/Application Support/zeropane/state.conf`.
- **Format (`version=1`)**:
  ```text
  # zeropane state v1
  version=1
  show_hidden=true
  window_size=1200x760
  left_dir=/Users/sim/Projects/zeropane
  right_dir=/Users/sim/Downloads
  left_sort=name:asc
  right_sort=modified:desc
  bookmark=/Users/sim/Projects
  bookmark=/Users/sim/Documents/Notes
  ```
- **Escaping**: Backslash-escape `\`, `\n`, and `\r` (`\\`, `\n`, `\r`) so arbitrary UTF-8 / Japanese / whitespace / special-character paths round-trip losslessly on single lines.
- **Validation & bounds**:
  - `MAX_BOOKMARKS = 64`; duplicate bookmark paths are ignored on load and toggle.
  - `window_size`: parsed as `<u32>x<u32>` and clamped to `MIN_WINDOW_SIZE = (640, 420)` .. `MAX_WINDOW_SIZE = (4096, 2560)`. Only updated from `WindowGeometry` when `!geom.maximized && !geom.full_screen && geom.physical_size.0 > 0 && geom.physical_size.1 > 0 && geom.scale_factor > 0.0`.
  - Unknown keys, unsupported values, or malformed lines are skipped safely without aborting parsing of valid lines.
  - On startup, restored `left_dir` and `right_dir` are checked with `path.is_dir()`; any non-existent or non-directory path falls back to `fs::default_start_dir()`.
- **Atomic writes**: Ensure parent directory exists via `fs::create_dir_all`, write full contents to a unique sibling temp file (`state.conf.tmp.<pid>.<counter>`), call `sync_all` / close, and atomically replace via `fs::rename`. Clean up temp file if writing or renaming fails. All I/O errors are handled via `Result` and never panic.
- **Save cadence**:
  - Save immediately when bookmarks change (`⌘D`, popover add/remove), `show_hidden` toggles, or either pane's sort configuration changes.
  - Flush once in `App::on_close` and `App::on_quit` to capture the latest `left.cwd`, `right.cwd`, and `window_size`.
  - Zero disk writes during normal folder navigation, typing, or interactive window resize drags.
  - Completely disabled (`persistence_path: None`) during headless CLI runs (`--scene`, `--snap`, `--tree`, `--script`, `--list-scenes`) and unit tests unless explicitly configured with a temp path.
- **Alternatives considered**: Adding `serde` + `serde_json` or `toml` was rejected to avoid ~15–30 transitive crates, proc-macro compile time overhead, and binary size bloat for 7 simple fields.

### 2. Quick Access + Bookmarks data model in `src/app.rs`
- **Choice**:
  - Define `QuickAccessKind` (`Home`, `Desktop`, `Documents`, `Downloads`, `Applications`, `Volumes`) with labels, macOS shortcut labels (`⇧⌘H`, `⇧⌘D`, `⇧⌘O`, `⌥⌘L`, `⇧⌘A`, none for `/Volumes`), and path resolution from `home_dir`:
    - `Home`: `home_dir` (fallback `/`)
    - `Desktop`: `home_dir/Desktop`
    - `Documents`: `home_dir/Documents`
    - `Downloads`: `home_dir/Downloads`
    - `Applications`: `/Applications`
    - `Volumes`: `/Volumes`
  - Define `BookmarksPopoverState { selected: usize, quick_access: Vec<QuickAccessItem> }` stored as `bookmarks_popover: Option<BookmarksPopoverState>` on `AppState`, alongside persistent `bookmarks: Vec<PathBuf>`.
  - Snapshot available Quick Access entries when opening the popover (filtering to directories that exist, or always including `Home` / `Applications` / `Volumes` plus existing `Desktop`/`Documents`/`Downloads`, with an overrideable helper for deterministic demo scenes and unit tests).
  - Combined popover index `0..total`:
    - `0..quick_access.len()` → Quick Access items.
    - `quick_access.len()..quick_access.len() + bookmarks.len()` → User Bookmarks.
  - Keep `selected` clamped cleanly whenever a bookmark is added or removed while the popover is open.
- **Interaction & priority**:
  - Opening the popover (`⌘B` or clicking `"bookmarks-trigger"`): blocked only while `pending_conflict.is_some()`. Cancels `path_jump`, `rename`, `new_folder`, clears `type_ahead`, closes empty filter bars, and calls `tx.blur()`.
  - When `bookmarks_popover.is_some()`, `on_key_capture` intercepts keys BEFORE normal pane/type-ahead handling:
    - `Escape` or `⌘B` → close popover.
    - `ArrowDown` / `ArrowUp` → move `selected` (clamped or wrapped cleanly; clamp is consistent with pane navigation).
    - `Enter` → jump active pane to highlighted item and close popover.
    - Unmodified digit `'1'..='9'` → jump immediately to `(digit - 1)` item if in range and close popover.
    - `Backspace` / `Delete` (no modifiers) → if `selected` points to a user bookmark, remove that bookmark and persist immediately.
    - `⌘D` → toggle active pane's current directory in bookmarks (and keep popover open with updated list so the user gets immediate visual feedback!).
    - Consume other unmodified printable keys while popover is open so they don't leak into pane type-ahead underneath.
  - Direct Finder shortcuts (`⇧⌘H`, `⇧⌘D`, `⇧⌘O`, `⌥⌘L`, `⇧⌘A`) and `⌘D` work from normal workspace mode (when no text input or conflict banner is active) and also close the popover if open before jumping.

### 3. Anchored dark popover overlay in `src/ui.rs`
- **Choice**:
  - Add a compact `"bookmarks-trigger"` button in `top_bar` trailing group (before `hidden-files-indicator` and `active-pane-badge`) displaying a subtle bookmark glyph + `"Bookmarks"` (highlighted with subtle accent border when popover is open or active folder is bookmarked).
  - In `ui::view`, when `state.bookmarks_popover.is_some()`, append two root children:
    1. Full-window transparent dismiss scrim: `el().key("bookmarks-backdrop").w_full().h_full().anchored_backdrop("bookmarks-trigger").on_press(|s: &mut AppState, _tx| s.close_bookmarks_popover())`.
    2. Floating dark popover card: `col().key("bookmarks-popover").w(340.0).max_h(440.0).anchored_fit("bookmarks-trigger", Side::Bottom, Align::End, 6.0)` with dark surface (`p.toolbar_bg`), crisp `1.0` border (`p.border`), subtle drop shadow, rounded corners (`8.0`), containing:
       - **Header**: `"Bookmarks"` title + active-pane target hint (`"Jump in Left Pane"` / `"Jump in Right Pane"`) + `[⌘B]` badge.
       - **Scrollable body** (`.grow(1.0).min_h(0.0).scroll_y(...)` so many bookmarks never overflow small windows):
         - Section label `QUICK ACCESS` + rows showing folder icon, name, optional macOS shortcut (`⇧⌘H`, etc.), and `1`–`9` digit badge when within the first 9 items.
         - Divider + Section label `BOOKMARKS` + rows showing folder icon, folder name + muted abbreviated path (`~/Projects/zeropane`), `1`–`9` digit badge (if total index < 9), and a clickable `×` remove button (`"bookmark-remove-{i}"`). When empty, a muted single-line hint (`"No bookmarks yet — press ⌘D to add current folder"`).
       - **Footer action**: clickable row/button (`"bookmarks-toggle-current"`) to `"Bookmark Current Folder  ⌘D"` or `"Remove Current Folder Bookmark  ⌘D"` depending on whether `active_pane.cwd` is already bookmarked.
- **Rationale**: Using Rune's built-in `anchored_backdrop` + `anchored_fit` guarantees proper paint order, hit testing (no click-through to underlying rows), automatic window-edge clamping on resize, and full headless `Runtime` testability (`rt.find`, `rt.click`, `--snap`) with zero extra dependencies.

### 4. macOS Menu Bar wiring (`src/main.rs`)
- Extend the `Go` menu with:
  - `Bookmarks…` (`"go-bookmarks"`, `"cmd+b"`)
  - `Toggle Bookmark` (`"go-toggle-bookmark"`, `"cmd+d"`)
  - `Home` (`"go-home"`, `"cmd+shift+h"`)
  - `Desktop` (`"go-desktop"`, `"cmd+shift+d"`)
  - `Documents` (`"go-documents"`, `"cmd+shift+o"`)
  - `Downloads` (`"go-downloads"`, `"cmd+alt+l"`)
  - `Applications` (`"go-applications"`, `"cmd+shift+a"`)
- Continue using `menu_item_with_shortcut` (`.key_equivalent(shortcut).keys_first()`) and assert all parsed shortcuts in `main.rs` unit tests.

## Risks / Trade-offs

- **Risk**: `on_close` and `on_quit` may both fire during a single macOS Quit (`⌘Q`) sequence → **Mitigation**: Track a `last_saved_snapshot: Option<PersistedState>` (or `dirty` comparison) inside `AppState` so `save_persisted_state()` becomes a zero-I/O no-op if nothing changed since the previous write.
- **Risk**: Clicking the remove (`×`) button inside a bookmark row could bubble `on_press` to the parent row and accidentally navigate to the removed bookmark → **Mitigation**: Separate the row's jump click area (`.grow(1.0)`) and the sibling remove button (`×`) side-by-side inside a non-clickable outer `row()` wrapper, completely avoiding nested `on_press` ambiguity!
- **Risk**: Saved `window_size` from a disconnected external 4K monitor could exceed a smaller laptop screen → **Mitigation**: Clamp persisted logical dimensions to sensible bounds (`640..=4096` × `420..=2560`) and let macOS/winit constrain windows to the active display naturally.
- **Risk**: Headless `--snap` / `--scene` or `cargo test` reading or clobbering the developer's real `~/Library/Application Support/zeropane/state.conf` → **Mitigation**: Detect headless tooling CLI flags in `main.rs` before reading/wiring persistence, clear `persistence_path` in `apply_demo_scene`, and keep `AppState::new` default `persistence_path = None` unless explicitly enabled by interactive startup or a temp-path test.
