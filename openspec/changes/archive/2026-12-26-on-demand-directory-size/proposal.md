# Proposal

## Why

Users currently have no way to inspect the total size of a directory or `.app` bundle in zeropane — directory rows always show `--` in the `Size` column, Quick Look metadata cards omit recursive folder size, and the status bar only reports sizes of selected regular files (resolving GitHub Issue #3 and Roadmap item "On-Demand Directory Size Calculation"). Calculating sizes eagerly on directory load would violate zeropane's lightweight-first discipline, so recursive size calculation must run strictly on demand off the UI thread with immediate cancellation whenever state changes.

## What Changes

- Add a dedicated, read-only, cooperatively cancellable off-UI-thread recursive directory size engine (`src/dir_size.rs`) with zero new crate dependencies and `#![deny(unsafe_code)]`:
  - Computes macOS Finder-consistent logical byte totals (`st_size`) and recursive file/entry counts across all entries (including dotfiles regardless of the hidden-files toggle).
  - Uses `lstat` (`symlink_metadata`) during recursion so directory symlinks are never followed (preventing symlink loops), while resolving a symlinked root target once when explicitly targeted.
  - Deduplicates hard-linked files (`nlink > 1`) by `(st_dev, st_ino)` without inserting ordinary `nlink == 1` files into the tracking set, stays within the starting volume's `st_dev` boundary to avoid crossing into `/Volumes` or virtual mounts, and skips unreadable subdirectories while flagging partial results (`~` prefix / skipped count note).
  - Supports single-pass active-pane traversal that simultaneously computes the pane's current directory total and every immediate child directory / `.app` bundle subtotal with zero extra I/O.
- Add automatic on-demand size calculation in opposite-pane Quick Look (`Space`) for directories and macOS `.app` bundles:
  - Starts off the UI thread after Quick Look's existing cursor debounce once metadata is shown, displays live `Calculating…` feedback, updates the metadata card and subtitle upon completion, and cancels immediately on cursor move, pane switch, or Quick Look close.
  - When a Quick Look calculation completes without cancellation for an entry currently listed in the active pane, populates that entry's `Size` column in place.
- Add user-triggered active-pane and selected-folder size calculation:
  - Expose `View -> Calculate Folder Size` (`⌃⌘S`) in the macOS menu bar and `Calculate Folder Size` (`⌃⌘S`) in the empty pane background context menu to calculate the active pane's current directory total (displayed in the bottom status bar) and simultaneously populate immediate child directory / `.app` bundle `Size` cells in that pane.
  - Expose `Calculate Size` on single directory / `.app` bundle row context menus and `Calculate Sizes` on multi-selection batch context menus containing one or more directories or `.app` bundles to compute and populate their `Size` cells on demand.
  - Integrate calculated folder sizes cleanly into `Size` column sorting (keeping uncalculated `--` entries ordered after calculated entries in both ascending and descending directions, and auto-re-sorting in place when the pane is already sorted by `Size`) and status bar selection summaries.
- Enforce strict lightweight lifecycle and non-blocking cancellation:
  - Run directory size calculations independently of mutating `active_op` transfers so browsing, Quick Look, and file operations remain non-blocking.
  - Show a delayed (`200 ms`) status-bar progress readout and clickable `Cancel (Esc)` control for long-running pane calculations (throttled updates, zero continuous animations), cancelable manually via `Escape` or automatically on directory navigation, manual refresh (`⌘R`/`⇧⌘R`), FSEvents updates, or window close (`⌘W`).
  - Retain calculated sizes strictly in memory for the pane's current directory and clear them immediately on navigation, refresh, or FSEvents updates so memory never grows unbounded.

## Capabilities

### New Capabilities

_(None — this change extends existing durable capabilities.)_

### Modified Capabilities

- `directory-browsing`: Add on-demand directory and `.app` bundle size calculation, per-pane in-memory `Size` column population, `Size` sort ordering with calculated vs uncalculated entries, context menu size actions, and immediate cancellation/invalidation on navigation, refresh, and FSEvents updates.
- `dual-pane-workspace`: Add `View -> Calculate Folder Size` (`⌃⌘S`) to the macOS menu bar, status bar display of active pane total folder size (including partial-result indicator) and delayed live calculation progress with `Cancel (Esc)`, and window-closed standby cancellation.
- `quick-look-preview`: Add automatic off-UI-thread recursive size calculation for directory and `.app` bundle metadata previews with immediate cancellation on target switch/close and propagation of completed sizes back to the active pane's `Size` column.

## Impact

- **New module**: `src/dir_size.rs` (pure-Rust, zero-dependency, macOS-native cancellable directory size walker + single-pass pane aggregator + unit tests).
- **Modified modules**: `src/fs.rs` (calculated directory/app size formatting & `SortColumn::Size` handling for uncalculated entries), `src/pane.rs` (in-memory directory size state & entry size application), `src/preview/mod.rs` and `src/ui/preview.rs` (metadata card live/completed/partial directory size display), `src/app/{mod,navigation,preview,input}.rs` (pane & Quick Look size job coordination, invalidation, context menus, `⌃⌘S` / `Escape` routing), `src/menu.rs` (`View -> Calculate Folder Size`), `src/ui/mod.rs` (status bar total size, delayed calculation progress, and cancel button), `src/main.rs` (deterministic devtools scene for headless verification).
- **Dependencies**: Zero new crates in `Cargo.toml`; `#![deny(unsafe_code)]` preserved across the crate.
- **Resource cost**: Zero startup, navigation, or idle CPU/memory overhead; calculation threads run strictly on user trigger and exit promptly on cooperative `AtomicBool` cancellation.
