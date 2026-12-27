# Design

## Context

See `proposal.md` for motivation and scope.

In `AppState` (`src/app/mod.rs`), each pane's browsing state lives inside a self-contained `PaneState` (`src/pane.rs`) storing `cwd: Location`, entries, stashed entries, `filter_query`/`filter_open`, `back_history`/`forward_history`, `sort`, single/multi-selection, `scroll_y`, `load_gen`, `load_state`, `dir_total_size`, and `calculated_dir_sizes`. Alongside `left` and `right`, `AppState` also maintains side-indexed state and external side-keyed integrations:

- `left_filter_edit` / `right_filter_edit` (`rune::TextEdit`)
- `last_local_dirs: [PathBuf; 2]` (persisted local fallback paths for SSH/ZIP panes)
- `pane_load_cancel: [Option<Arc<AtomicBool>>; 2]` (cancellation flags for in-flight directory loads)
- `pane_size_jobs: [Option<ActiveDirSizeJob>; 2]` (in-flight per-pane directory size workers capturing `PaneSide`, `load_gen`, and `job_id`)
- `deferred_watch_refresh: [bool; 2]` and `dir_watcher: Option<DirWatcher>` (FSEvents left/right subscriptions)
- `active_op: Option<ActiveOp>` (`BatchProgress.source_pane: Option<PaneSide>`)
- Rune scroll viewport keys (`PaneSide::Left.scroll_key()` = `"pane-left-scroll"`, `PaneSide::Right.scroll_key()` = `"pane-right-scroll"`)
- `preview: Option<PreviewState>` (always shadows `self.active.opposite()`)

Both `SshSessionManager` and `ZipIndexCache` are keyed by target/archive identity across both panes rather than by `PaneSide`.

## Goals / Non-Goals

**Goals:**
- Execute `Swap Panes` (`⌘U`) in O(1) memory with zero disk or network I/O for ready panes while keeping every side-indexed field, scroll viewport, watcher subscription, and persisted snapshot synchronized.
- Execute `Match Opposite Pane` (`⇧⌘U`) cleanly across `Location::Local`, `Location::Ssh`, and `Location::Zip` by reusing `navigate_pane`, `SshSessionManager`, and `ZipIndexCache`.
- Guarantee zero stale-side completion races when a swap occurs during an in-flight directory load or size calculation.
- Maintain zero new dependencies, zero background timers, and zero idle redraws.

**Non-Goals:**
- Copying sort order, quick filter query, or history stacks during `Match Opposite Pane` (it is strictly a directory navigation of the opposite pane).
- Adding persistent toolbar buttons or extra bottom status bar hints (shortcuts live in the native macOS `View` menu and keyboard capture).
- Persisting active Quick Look state across swaps or matches.

## Decisions

### 1. Keep active focus on the same physical side on Swap Panes, and close Quick Look first on both actions
- **Decision**: `Swap Panes` leaves `self.active` unchanged (e.g., if the left pane is active, the left pane remains active after swapping, now showing what was on the right). Both `Swap Panes` and `Match Opposite Pane` close any open Quick Look preview (`close_preview(tx)`) before mutating pane layout.
- **Rationale**: Keeping physical-side focus matches Midnight Commander / Total Commander muscle memory (`Ctrl+U` -> `⌘U`). Closing Quick Look first ensures `Swap Panes` reveals both swapped listings immediately without stale preview state and `Match Opposite Pane` never updates a pane invisibly behind a preview overlay.
- **Alternatives considered**:
  - *Follow-content focus (flip `self.active` and keep Quick Look open on the flipped side)*: Rejected per user preference for physical-side focus stability and simpler Quick Look semantics.
  - *Keep Quick Look open silently during Match Opposite Pane*: Rejected because the user gets no visual confirmation that the opposite pane matched.

### 2. Keyboard shortcuts `⌘U` (Swap Panes) and `⇧⌘U` (Match Opposite Pane) in the `View` menu
- **Decision**: Bind `Swap Panes` to `cmd+u` and `Match Opposite Pane` to `cmd+shift+u` in `src/menu.rs` under the `View` menu (after a separator below `Calculate Folder Size`), both marked `keys_first()`, and route them in `AppState::on_key_capture` using `is_letter_key(&ev.key, tx.key_base(), 'u')`.
- **Rationale**: Both shortcuts use a single letter key (`U`) with identical physical behavior on JIS and US keyboards—unlike `⌘=`, which requires `Shift+-` on JIS layouts. Grouping both under `U` (`⌘U` swap, `⇧⌘U` unify/match) keeps mnemonic overhead minimal and avoids all macOS system shortcuts. Using `keys_first()` plus `tx.text_focused()` ensures focused inline text fields are never hijacked.
- **Alternatives considered**:
  - *`⌘=` for Match Opposite Pane*: Rejected because `=` is shifted on JIS keyboards.
  - *`⌘E` for Match Opposite Pane*: Viable, but user chose `⇧⌘U` to pair both dual-pane layout actions on `U`.
  - *Splitting across `View` and `Go` menus*: Rejected in favor of keeping both dual-pane layout commands together in `View`.

### 3. In-place `Swap Panes` synchronization and async-job safety
- **Decision**: Implement `AppState::swap_panes(&mut self, tx: &mut Tx) -> bool` in `src/app/navigation.rs`:
  1. Return `false` if `self.window_closed || self.has_modal_banner()`.
  2. Dismiss transient UI (`self.dismiss_transient_ui(tx)`), close empty filter bars on both sides (`close_empty_filter_bar`), clear `last_click`, clear drag hover targets, and `tx.blur()`.
  3. Close Quick Look if open (`self.close_preview(tx)`).
  4. Cancel any in-flight `pane_size_jobs` on both sides (`cancel_pane_size_job(Left/Right)`). Completed `dir_total_size` and `calculated_dir_sizes` live inside `PaneState` and move intact.
  5. Capture whether each pane is currently in `PaneLoadState::Loading` (along with its `cwd`, `pending_select_name`, and `pending_fallback_index`), and cancel both `pane_load_cancel` flags so pre-swap worker threads stop early.
  6. Swap symmetric state in memory:
     - `std::mem::swap(&mut self.left, &mut self.right)`
     - `std::mem::swap(&mut self.left_filter_edit, &mut self.right_filter_edit)`
     - `self.last_local_dirs.swap(0, 1)`
     - `self.deferred_watch_refresh.swap(0, 1)`
  7. If `self.active_op` has `batch.source_pane: Some(side)`, flip it to `Some(side.opposite())`.
  8. Bump `load_gen` on any pane that had an in-flight load (or had a cancel handle active, e.g., in-place refresh) and re-dispatch its load/refresh on its *new* `PaneSide` without recording history, fencing out any late pre-swap callback even if both panes previously shared the same `load_gen`.
  9. Bump `revision` on both panes, synchronize both Rune scroll containers via `tx.scroll_to_instant(side.scroll_key(), 0.0, self.pane(side).current_scroll_y())`, call `self.sync_directory_watcher()`, set a concise status notice (`"Swapped panes"`), call `self.flush_persisted_state()`, and call `tx.instant()`.
- **Rationale**: Swapping `PaneState` directly achieves zero I/O for ready panes while cancelling and re-dispatching only active in-flight loads completely eliminates `PaneSide`/`load_gen` cross-wire races.

### 4. `Match Opposite Pane` reuses `navigate_pane`
- **Decision**: Implement `AppState::match_opposite_pane(&mut self, tx: &mut Tx) -> bool` in `src/app/navigation.rs`:
  1. Return `false` if `self.window_closed || self.has_modal_banner()`.
  2. Guard `matches!(self.active_pane().load_state, PaneLoadState::Error(_))` — do not overwrite the opposite pane with an unreadable error location.
  3. Dismiss transient UI (`self.dismiss_transient_ui(tx)`), close empty filter bar on active side, clear `last_click`, and `tx.blur()`.
  4. Close Quick Look if open (`self.close_preview(tx)`).
  5. Let `opposite = self.active.opposite()` and `target_dir = self.active_pane().cwd.clone()`.
  6. If `self.pane(opposite).cwd == target_dir`: set `self.status_notice = Some("Opposite pane already matches".to_owned())` and return `true` (avoiding redundant disk/SFTP/ZIP I/O while still reflecting any closed Quick Look).
  7. Capture `select_name = self.active_pane().selected_entry().filter(|e| e.kind != EntryKind::Parent).map(|e| e.name.clone())`.
  8. Call `self.navigate_pane(opposite, target_dir, select_name)` (which pushes the opposite pane's departed directory onto its Back history stack, preserves its sort order, clears its quick filter, cancels any in-flight load/size job on `opposite`, syncs FSEvents watching, and reuses active SSH sessions and ZIP caches).
  9. Keep `self.active` unchanged, set a concise status notice (or clear error), and call `tx.instant()`.
- **Rationale**: Reusing `navigate_pane` guarantees uniform behavior across `Local`, `Ssh`, and `Zip` locations and inherits all existing history, watcher, session-reconciliation, and cache-retention invariants automatically.

## Risks / Trade-offs

- **[Risk] Pre-swap async directory load or refresh callback completes after `swap_panes` with a matching `load_gen`** → **Mitigation**: Always cancel both `pane_load_cancel` tokens, bump `load_gen` when a load/refresh was in flight, and re-dispatch on the new `PaneSide` so any late pre-swap result is rejected by generation fencing.
- **[Risk] Modal confirmation banners (`ConflictPrompt` / `RemoteDeletePrompt`) allow `⌘U` / `⇧⌘U` to fall through to native `View` menu equivalents** → **Mitigation**: Guard `has_modal_banner()` inside `swap_panes` and `match_opposite_pane` AND consume `⌘U` / `⇧⌘U` inside `handle_conflict_key` (while `handle_remote_delete_key` already consumes all `⌘` keys other than `⌘Q`/`⌘W`/`⌘M`/`⌘H`).
- **[Risk] Rune scroll containers retain the pre-swap scroll offset visually after `std::mem::swap`** → **Mitigation**: Call `tx.scroll_to_instant(PaneSide::Left.scroll_key(), 0.0, self.left.current_scroll_y())` and the equivalent for `Right` immediately inside `swap_panes`.
- **[Risk] `Swap Panes` during an in-place `refresh_pane` (where `load_state` is still `Ready` while a background refresh is in flight)** → **Mitigation**: Detect in-flight loads via `pane_load_cancel[idx].is_some()` (not only `PaneLoadState::Loading`): if `load_state == Loading`, re-run `navigate_pane_with_history(..., false)`; if `load_state == Ready` with an active cancel handle, bump `load_gen` and re-run `refresh_pane` on the new side.
