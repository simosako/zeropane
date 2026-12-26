# Design

## Context

See [proposal.md](proposal.md) for motivation and user-facing scope (GitHub Issue #3 and Roadmap item 2).

Current architecture constraints shaping this design:
- **Zero-dependency, safe Rust**: `#![deny(unsafe_code)]` across the crate; avoid adding walkdir/jwalk crates when a tight iterative `std::fs::read_dir` stack walker suffices with full control over cancellation, `st_dev` checks, and `nlink` deduplication.
- **Event-driven Rune runtime**: UI updates happen via `AppHandle::update` / `AppHandle::update_if` from background threads (`rune::task::spawn`) and one-shot `Tx::wake_after` timers; settled views must perform zero redraws and run zero background polling loops.
- **Existing cancellation & progress patterns**:
  - `src/ops.rs` defines `TransferControl` (`Arc<AtomicBool>`) for cooperative cancellation.
  - `src/app/operations.rs` uses a `200 ms` delayed progress reveal (`PROGRESS_SHOW_DELAY`) and `100 ms` worker progress throttling (`PROGRESS_EMIT_INTERVAL`) to prevent UI flicker on fast operations and keep redraw rates bounded on slow ones.
- **Independent per-pane model**: `PaneState` owns `cwd`, `entries`, `stashed_entries` (for hidden-files toggle and quick filter), `sort`, `load_gen`, and `revision`. Invalidation triggers already funnel through `navigate_pane_with_history`, `refresh_pane_with_options`, `handle_fs_watch_event`, and `handle_window_close`.
- **Quick Look pipeline**: `AppState::preview_loader` (`rune::Latest<PreviewOutcome>`, 35 ms debounce) loads metadata off the UI thread. Because `Latest` is suited to short-lived loads without cooperative mid-walk cancellation or streaming progress, recursive directory size calculation should run as a dedicated cancellable worker triggered once the debounced metadata outcome arrives (or skipped when the pane already has a cached size for that entry).

## Goals / Non-Goals

**Goals:**
- Provide a single, cohesive, cooperatively cancellable off-UI-thread directory size calculation engine (`src/dir_size.rs`) shared across Quick Look previews, single/batch row calculations, and full-pane calculations.
- Compute both the active pane's total directory size and all immediate child directory / `.app` bundle subtotals in a single filesystem traversal pass when `Calculate Folder Size` (`⌃⌘S`) is invoked.
- Keep directory size calculations completely non-blocking and independent of mutating `active_op` file transfers, with prompt cancellation on any invalidating event.
- Maintain strictly bounded memory: retain calculated sizes only in the current `PaneState`'s entries/metadata and clear them on navigation, refresh, or FSEvents updates.

**Non-Goals:**
- Persistent cross-session caching or global LRU directory-size caches (unbounded memory and stale-data complexity).
- Physical disk-allocated size (`st_blocks * 512`) or APFS purgeable/clone accounting — logical size (`st_size`) matches existing `zeropane` file sizes and Finder's primary size column.
- Recursive calculation of the synthetic `..` parent row in Quick Look.
- Background/eager folder size calculation on startup or directory entry.

## Decisions

### 1. Dedicated pure-Rust iterative walker in `src/dir_size.rs`
- **Decision**: Implement an explicit stack-based iterative directory walker (`Vec<WalkFrame>`) in a new module `src/dir_size.rs` using `std::fs::read_dir` and `std::fs::symlink_metadata` (`std::os::unix::fs::MetadataExt`), sharing a cooperative `Arc<AtomicBool>` cancellation flag.
- **Why over external crates (`walkdir`, `jwalk`)**: Zero new dependencies, explicit control over single-pass per-child attribution (`WalkFrame` carries `child_bucket: Option<usize>`), exact `nlink > 1` hardlink deduplication, `st_dev` volume boundary enforcement, and frequent cancellation checks (every entry / directory boundary) so huge trees cancel in microseconds.
- **Traversal semantics**:
  - **Root resolution**: Resolve the top-level target once via `fs::metadata(root)` so calculating a symlinked folder explicitly chosen by the user works naturally; capture `root_dev = root_meta.dev()`.
  - **Recursion**: Use `fs::symlink_metadata(&child_path)` for all descendants. Never follow symlinks to directories; count symlinks themselves by `symlink_metadata.len()` (or skip symlink payload size—wait: `lstat.len()` for a symlink is its target path byte length, which is tiny and matches `stat`/`du`; regular files use `meta.len()`). Better yet, count regular files (`file_type.is_file()`) by `meta.len()` and increment `file_count`, and treat symlinks without recursing so directory symlinks can never loop.
  - **Hardlink deduplication**: Only when `meta.nlink() > 1`, insert `(meta.dev(), meta.ino())` into `seen_inodes: HashSet<(u64, u64)>` and skip byte accumulation if already seen. Ordinary `nlink == 1` files never touch `seen_inodes`, keeping memory near zero for typical directory trees.
  - **Volume boundary**: Before pushing a subdirectory onto the walk stack, skip it if `meta.dev() != root_dev` (prevents `/` from wandering into `/Volumes/*`, `/dev`, or Time Machine snapshots). Note: on macOS APFS, firmlinks under `/` (such as `/Users` or `/Applications` living on the Data volume) have a different `st_dev` than `/`; skipping foreign devices keeps `/` bounded and safe while navigating into `/Users` or `/Volumes/Disk` sets `root_dev` to that volume and calculates normally.
  - **Unreadable subdirectories**: Increment `skipped_dirs: u64` on `read_dir` or metadata errors and continue walking rather than aborting. Expose `is_partial() -> bool { self.skipped_dirs > 0 }`.
  - **Hidden files**: Always traverse dotfiles regardless of `AppState::show_hidden` so reported folder sizes reflect actual disk contents.

### 2. Single-pass active-pane traversal with immediate-child attribution
- **Decision**: Expose three clean entry points on `src/dir_size.rs` backed by the same iterative core:
  1. `calculate_dir_size(path, control, on_progress) -> Option<DirSizeResult>` (used by Quick Look and single-entry calculation).
  2. `calculate_entries_sizes(targets, control, on_progress) -> Option<Vec<(PathBuf, DirSizeResult)>>` (used by multi-selection `Calculate Sizes`, emitting per-entry completion as each target finishes or at completion).
  3. `calculate_pane_directory(cwd, control, on_progress) -> Option<PaneDirSizeResult>` returning `total: DirSizeResult` plus `child_sizes: Vec<(PathBuf, DirSizeResult)>` for every immediate subdirectory / `.app` bundle under `cwd`.
- **Single-pass attribution mechanics**:
  - Top-level `read_dir(cwd)` enumerates direct children.
  - Direct regular files contribute directly to `total`.
  - Direct directories / `.app` bundles (whose `st_dev == root_dev`, or whose own `st_dev` is used if the direct child is itself a mount point? — Keep strict `st_dev == root_dev` for consistency with `total`, so child subtotals never exceed `total`; unreadable direct children mark `skipped_dirs += 1`) each get a bucket index in `child_buckets: Vec<(PathBuf, DirSizeResult)>`.
  - Descendant stack frames inherit `bucket_idx`, adding each counted file's `bytes` and `file_count` to both `child_buckets[bucket_idx]` and `total` (handling cross-child hardlinks by deduplicating `seen_inodes` per child for child buckets and globally for `total`? Keeping one `seen_inodes` for `total` and `nlink > 1` check per bucket or sharing one `seen_inodes`—specifically, tracking `(bucket_idx, dev, ino)` for child buckets only when `nlink > 1` ensures each child folder's displayed size is self-consistent while `total` avoids double-counting hardlinks shared across two sibling folders, still with zero overhead for `nlink == 1` files!).
- **Why**: Computing `total` and all immediate child `Size` cells in one pass costs zero extra syscalls and lets users immediately sort by `Size` to spot the largest subdirectories.

### 3. Data model in `src/fs.rs`, `src/pane.rs`, and `src/preview/mod.rs`
- **Entry representation (`src/fs.rs`)**:
  - Add `pub size_partial: bool` (default `false`) to `DirEntry` alongside existing `size_bytes: Option<u64>` and `size_label: String`.
  - Add `DirEntry::apply_calculated_size(&mut self, bytes: u64, partial: bool)` which sets `size_bytes = Some(bytes)`, `size_partial = partial`, and `size_label = format_calculated_size(bytes, partial)` (`"4.8 GB"` or `"~4.8 GB"`).
  - Update `compare_entries_with_spec` for `SortColumn::Size`: when comparing two entries in the same `sort_group`, order `(Some(a), Some(b))` by direction (`Ascending` / `Descending`), always order `Some(_)` before `None` in BOTH directions, and tie-break `(None, None)` or equal sizes by case-insensitive `Name` ascending.
    - *Note*: Check existing unit test `sort_entries_orders_name_size_and_modified_keeping_parent_and_dirs_first` in `src/fs.rs` (which currently asserts `Notes.app` (`None`) came first in `Size` ascending); update that test and spec deliberately to match the improved `None`-last ordering!
- **Per-pane state (`src/pane.rs`)**:
  - Add `pub dir_total_size: Option<DirSizeResult>` to `PaneState` (cleared in `begin_navigation`, `begin_refresh`, and `apply_listing_result`).
  - Add `PaneState::apply_calculated_entry_size(&mut self, path: &Path, result: &DirSizeResult) -> bool` and `PaneState::apply_pane_dir_size(&mut self, result: PaneDirSizeResult) -> bool`:
    - Updates matching entries across BOTH `self.entries` and `self.stashed_entries` (so calculated sizes survive toggling hidden files or clearing quick filter within the same directory!).
    - If `self.sort.column == SortColumn::Size`, re-sorts `self.entries` in place while preserving `selected` entry, `selection_anchor`, `selected_paths`, and scrolling cursor into view.
    - Bumps `self.revision`.
  - Update `PaneState::selected_summary()` to return `(selected_count, total_known_bytes, known_count, any_partial)` summing `entry.size_bytes` across all selected entries (files + calculated dirs/apps).
- **Quick Look metadata state (`src/preview/mod.rs` & `src/ui/preview.rs`)**:
  - Add `DirSizeDisplay` enum on `MetadataPreview`:
    - `None` (regular files, binaries, and `..` — uses existing `size_label`)
    - `Calculating { bytes_so_far: u64, files_so_far: u64 }`
    - `Ready(DirSizeResult)`
  - In `preview_metadata_body`, always render the `Size` row for directories and `.app` bundles (alongside `Contents` for directories):
    - While `Calculating`: `"Calculating…"` (or `"Calculating… (1.4 GB, 12,340 files)"` once non-zero progress arrives).
    - When `Ready`: `"[~]<formatted> (<exact_bytes> bytes • <N> files)"` (and if `skipped_dirs > 0`, show a subtle note banner `"<N> unreadable folder(s) skipped"`).
  - Also update `PreviewState::file_size` (and `subtitle()`) once `Ready` so the preview header subtitle reflects the calculated size too.

### 4. Independent job lifecycle, cancellation, and throttling (`src/app/`)
- **Two independent job slots on `AppState`** (completely separate from `active_op`):
  - `pane_size_jobs: [Option<ActiveDirSizeJob>; 2]` — at most one active calculation per pane (`Left` / `Right`), tagged with `(pane_load_gen: u64, job_id: u64, mode: PaneSizeJobMode, control: TransferControl, started_at: Instant, reveal_progress: bool, progress: DirSizeProgress)`.
  - `preview_size_job: Option<ActivePreviewSizeJob>` — at most one active Quick Look directory size calculation, tagged with `(preview_rev: u64, path: PathBuf, control: TransferControl)`.
- **Why separate from `active_op`**:
  - `can_mutate()` checks `self.active_op.is_none()` — keeping size jobs separate guarantees file copy/move/trash/rename/compress/extract are NEVER blocked by a running folder size calculation.
  - Each pane can cancel independently when it navigates, refreshes, or receives an FSEvents event, without disturbing the opposite pane.
- **Triggering Quick Look auto-calculation**:
  - When `apply_preview_outcome` receives `PreviewPayload::Metadata` for `EntryKind::Directory | EntryKind::AppBundle` (never `EntryKind::Parent`), check if the active pane already has a cached `size_bytes` for `outcome.path`.
    - If cached: immediately populate `DirSizeDisplay::Ready(...)` without spawning a thread.
    - If not cached: set `DirSizeDisplay::Calculating { .. }` and spawn the off-thread `calculate_dir_size` worker (only when `app_handle.is_some()` so headless tests/scenes stay deterministic unless explicitly driven).
  - Note: Because `preview_loader` (`rune::Latest`) already debounces cursor movement by 35 ms, spawning from `apply_preview_outcome` automatically inherits the 35 ms debounce so rapid `↑`/`↓` scrolling over directories never spawns intermediate threads!
  - Whenever `teardown_preview_resources`, `refresh_preview_for_active`, `close_preview`, `set_active_pane` (if shadowing), or `handle_window_close` runs, call `cancel_preview_size_job()`.
  - When the Quick Look size job completes with matching `preview_rev` and `source_path`: update `PreviewState` AND propagate the result to the active pane's entry via `apply_calculated_entry_size` (provided the active pane's `load_gen` still matches and the entry exists).
- **Progress throttling & delayed status bar reveal**:
  - Worker throttles progress callbacks to every `100 ms` (checking `control.is_cancelled()` every directory/file and skipping UI dispatch once cancelled).
  - When starting a `pane_size_job`, schedule a single one-shot `tx.wake_after(PROGRESS_SHOW_DELAY)` (`200 ms`), identical to `active_op`. `poll_dir_size_progress_reveal` marks `reveal_progress = true` once elapsed; settled calculations schedule zero wakeups.
- **Status bar priority (`src/ui/mod.rs`)**:
  - Existing priority order stays intact: `active_drag` > `external_drop` > `path_jump.error` > `active_op` (cancelling / progress bar) > `active_pane_size_job` (when `reveal_progress` is true, showing live progress text + clickable `Cancel (Esc)` button in trailing slot) > `status_notice` > normal pane summary (now including `(Total: <size>)` when `pane.dir_total_size` is `Some`).
- **`Escape` key precedence (`src/app/input.rs`)**:
  1. `cancel_active_op()` (active mutating transfer)
  2. `close_preview(tx)` (closes Quick Look and cancels any `preview_size_job`)
  3. `cancel_pane_size_job(self.active)` (cancels active pane's running size calculation)
  4. `clear_selection()` / `clear_quick_filter()`

### 5. Invalidation hooks
Every place that changes or reloads a pane's directory calls `cancel_pane_size_job(side)` and clears `pane.dir_total_size`:
- `navigate_pane_with_history`
- `refresh_pane_with_options` (covers `⌘R`, `⇧⌘R`, post-file-op refreshes, and FSEvents `handle_fs_watch_event` / `refresh_pane_quietly`)
- `handle_window_close` (cancels both panes' size jobs and `preview_size_job`, leaving `dir_total_size` cleared on reopen refresh)
- Starting a new size calculation on `side` cancels any prior running job on `side` first.

## Risks / Trade-offs

- **[Risk] Large trees (e.g., `/Users`, `node_modules`) taking several seconds** → Mitigation: Non-blocking background thread, `100 ms` throttled progress updates, `200 ms` delayed reveal, immediate `AtomicBool` cooperative cancellation on `Escape`, navigation, refresh, FSEvents, or Quick Look cursor move.
- **[Risk] macOS APFS firmlinks under `/` (e.g., `/Users`, `/Applications` on the Data volume have different `st_dev` than `/`)** → Mitigation: Enforcing `st_dev == root_dev` prevents `/` from accidentally scanning `/Volumes/*` external drives or synthetic mounts; navigating directly into `/Users` or `/Applications` sets `root_dev` to the Data volume and computes full sizes accurately. Document this behavior clearly in tests and code comments.
- **[Risk] Changing `Size` sort order for `None` entries (`Notes.app` / uncalculated dirs) in Ascending order** → Mitigation: Putting `None` after `Some(_)` in both Ascending and Descending is strictly more usable once folders can have mixed calculated/uncalculated states; update the existing `sort_entries` unit test in `src/fs.rs` to reflect this intentional spec change.
- **[Risk] Stale worker completion racing with rapid refresh/navigation** → Mitigation: Fence every worker callback with `(side, expected_load_gen, job_id)` for pane jobs and `(preview_rev, path)` for Quick Look jobs, plus check `control.is_cancelled()` both inside the worker and on the UI thread before applying.
- **[Risk] Headless scenes/tests spawning live filesystem walks** → Mitigation: Gate worker thread spawning on `self.app_handle.is_some()` (consistent with `navigate_pane` and `open_terminal_picker`), provide deterministic setters/helpers for unit and runtime tests, and add a deterministic devtools scene (`dir-size`) in `src/main.rs` for visual `--snap` / `--tree` verification.
