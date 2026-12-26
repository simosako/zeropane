# Design

## Context

See `proposal.md` for motivation and scope. Currently in `zeropane`:

- `src/ops.rs` performs recursive copies via `copy_entry_recursive` -> `copy_regular_file_with`, using APFS `clonefile(2)` on same-volume regular files and falling back to `std::fs::copy(src, dst)` otherwise. There is no cancellation check or progress callback inside copy/move loops.
- `src/app/operations.rs` executes single and batch transfers one top-level `QueuedTransfer` at a time via `rune::task::spawn`, storing `ActiveOp { remaining, progress }` on `AppState` and setting a static `status_notice`.
- `src/ui/mod.rs` renders a compact `28 px` `status_bar` showing `status-summary` on the left and `status-shortcuts` on the right.
- `src/app/mod.rs` already drives event-driven one-shot wakeups through `AppSpec::poll` + `tx.wake_after(...)` (used by media preview strictly while playing), maintaining zero idle redraws when settled.

## Goals / Non-Goals

**Goals:**
- Provide live, throttled byte/item progress and cooperative `AtomicBool`-based mid-transfer cancellation across all copy and move workflows (`F5`, `F6`, `⌘V`, `⌥⌘V`, in-app drag-and-drop, external drop-in, single and batch, Keep Both and Overwrite).
- Preserve macOS APFS `clonefile(2)` fast cloning with zero regression and zero visual flicker for fast operations (`< 200 ms`).
- Guarantee safe partial-artifact cleanup on cancellation (never deleting sources on cross-volume move, never corrupting pre-existing overwrite targets).
- Introduce a clean, minimal `TransferControl` / `TransferProgress` model that upcoming `.zip` compress/extract via `ditto` can reuse directly.
- Maintain zero new dependencies, `#![deny(unsafe_code)]`, and zero idle CPU/GPU redraws once settled.

**Non-Goals:**
- Adding a separate floating progress window or multi-job concurrent transfer queue (transfers remain single-active-operation guarded as today).
- Adding continuous 60 fps animated spinners or animated indeterminate shimmer bars (would violate lightweight GPU discipline).
- Adding mid-operation cancellation to atomic metadata operations (`Rename`, `CreateFolder`, `Trash`) or `Undo`/`Redo` history execution in this change.

## Decisions

### 1. Reusable `TransferControl` (`Arc<AtomicBool>`) and `TransferProgress` Snapshot
Introduce small, allocation-light types in `src/ops.rs`:
- `TransferControl` holding `cancel: Arc<AtomicBool>` (with `new()`, `cancel()`, `is_cancelled()`).
- `TransferProgress` holding:
  - `bytes_done: u64`
  - `bytes_total: Option<u64>`
  - `files_done: u64`
  - `current_entry_name: Option<String>` (optional nested file name or top-level item name)
- `TransferError` (internal to `src/ops.rs`) distinguishing `TransferError::Cancelled` from `TransferError::Io(io::Error)` so OS `ErrorKind::Interrupted` (`EINTR`) is never confused with user cancellation.
- `OpOutcome::Cancelled` returned cleanly from `execute_transfer_with_progress(...)` (while keeping `execute_transfer(...)` as a thin convenience wrapper for existing callers/tests).

**Rationale**: An explicit `TransferError::Cancelled` variant avoids conflating POSIX signal `EINTR` with user cancel, and `Arc<AtomicBool>` has negligible overhead (~1 atomic relaxed load per 256 KiB chunk or directory entry) and is trivially reusable for cancelling a child `/usr/bin/ditto` process in the next roadmap item.

**Alternative considered**: Sending cancel over a `std::sync::mpsc` channel. Rejected because checking a channel inside a tight copy loop is heavier and less ergonomic than a lock-free `AtomicBool`.

### 2. Chunked Byte Copy (`256 KiB`) Preserving APFS `clonefile(2)` Fast Path
In `copy_regular_file_with`:
1. Check `control.is_cancelled()` before starting the file.
2. If same-volume APFS `clonefile(2)` is eligible, call `cloner(src, dst)` first. On `CloneAttempt::Cloned`, record `bytes_done += src_meta.len()`, `files_done += 1`, and emit throttled progress. This preserves O(1) CoW cloning while letting multi-thousand-file APFS directory trees still report progress and cancel cleanly between entries.
3. Otherwise (cross-volume or non-APFS fallback), open `src` (`File::open`) and create `dst` (`OpenOptions::new().write(true).create_new(true)`), and stream via a reusable `256 KiB` heap buffer (`vec![0u8; 256 * 1024]`, allocated once per `CopyContext` on first fallback copy rather than per file):
   - Loop: check `control.is_cancelled()` → `read` (retrying `EINTR`) → `write_all` → increment `bytes_done` → report throttled progress.
   - Apply original file permissions after writing completes cleanly.
   - Using `create_new(true)` also ensures we never clobber a concurrently created file at `dst`, matching `clonefile(2)`'s `EEXIST` semantics.

**Rationale**: `256 KiB` balances macOS APFS/SMB/USB sequential throughput against < 10 ms cancellation latency even on slow external drives or network shares, and reusing a single buffer on `CopyContext` avoids per-file heap churn.

**Alternative considered**: Calling `std::fs::copy` and only checking cancellation between files. Rejected because copying a single multi-gigabyte `.iso` / `.mov` file across volumes would neither report byte progress nor be cancellable until finished.

### 3. Bounded Cancellable Pre-Scan for Determinate Totals
Before copying a top-level item:
- If `symlink_metadata(src)` is a regular file (or symlink): `bytes_total = Some(meta.len())` immediately in O(1) time.
- If `src` is a directory: run a bounded iterative stack walk (avoiding deep recursion stack overflow) checking `control.is_cancelled()` on every entry:
  - Caps: `MAX_PRESCAN_ENTRIES = 50_000` entries and `MAX_PRESCAN_DURATION = Duration::from_millis(400)`.
  - If completed within bounds, `bytes_total = Some(sum)` (determinate percentage & progress bar).
  - If either cap is reached, stop pre-scanning immediately and start copying with `bytes_total = None` (indeterminate mode showing formatted bytes copied and files copied).
- For multi-item batches: if all remaining top-level items in `queue` are inspected lightly or tracked across the batch, `BatchProgress` tracks `batch_started_at: Instant` and `progress_visible: bool` across the **entire batch** (not reset per item), so copying 500 small files across volumes reveals the progress bar once the batch crosses `200 ms` and keeps it steady until completion (pausing cleanly if a conflict banner appears).
  - For each top-level step, `ActiveOp` displays both batch item index (`2/5`) when `total > 1` and current step byte/file progress (and if a flat batch of regular files has cheap O(N) total bytes computed on the worker or cached from `DirEntry::size_bytes`, total batch bytes can optionally be summed; keeping current-item bytes + batch `k/N` is always exact even when `Skip` or `Keep Both` conflicts alter remaining items mid-batch!).
  - Wait — let's double-check that! Using **current-item byte progress + batch `k/N` item progress** for multi-item batches (or summing exact `bytes_done` across all completed items in the batch when all top-level items are regular files?):
    - Showing `Copying 2/5 "clip2.mov" — 45% (912 MB / 2.0 GB)` for multi-item batches with large files, and `Copying 14/200 "photo014.jpg" (28.4 MB)` when individual files are tiny, is super clear, never lies if a later folder exceeds pre-scan bounds or gets skipped in a conflict banner, and requires zero upfront UI-thread stat calls! And for the progress bar fill on a batch of tiny files: when current item `bytes_total` is tiny or 0, `(completed + skipped + errors) / total` gives smooth batch-level progress! Let's make `LiveOpProgress::fraction()` return:
      - Single item (`total == 1`): `bytes_done / bytes_total` when `bytes_total > Some(0)`, else `None` (indeterminate).
      - Multi-item batch (`total > 1`): `(done_items + current_item_fraction) / total` (always smooth and determinate across the batch, combining item progress with in-flight byte fraction of the active file/folder!). That handles BOTH 1 huge 10 GB file AND 500 small files seamlessly!

### 4. Safe Staged Overwrite for Cross-Volume Moves
Currently `perform_overwrite_transfer` for `TransferKind::Move` runs `replace_with_backup(target, &backup, || move_entry(src, target))`.
For a slow cross-volume move overwrite, renaming `target` to `.zeropane-backup` *before* copying `src` would temporarily hide `target` during the copy. Instead:
1. Attempt atomic `fs::rename(src, target)` inside `replace_with_backup` only when `src` and `dst_dir` share the same `dev()` (instant same-volume swap).
2. When `src` and `dst_dir` are on different volumes (or if `rename` returns `EXDEV`): stage the cancellable chunked copy into `.zeropane-stage` first (leaving `target` completely untouched during the long copy!), check `control.is_cancelled()` before swapping, swap `.zeropane-stage` into `target` via `replace_with_backup`, and remove `src` only after `target` is safely installed.
3. If cancelled at any point before the final swap: remove `.zeropane-stage`, leaving **both `src` and original `target` 100% untouched**.

### 5. Delayed Reveal (`200 ms`) & Throttled Emission (`100 ms`) with Zero Idle Polling
- Constants:
  - `PROGRESS_SHOW_DELAY = Duration::from_millis(200)`
  - `PROGRESS_EMIT_INTERVAL = Duration::from_millis(100)`
- When a transfer operation starts (or resumes after a conflict banner):
  - Assign a fresh monotonic `op_id: u64` on `AppState` (`next_op_id`), store `started_at: Instant::now()`, `progress_visible: false`, and `control: TransferControl::new()` in `ActiveOp`.
  - Schedule a single one-shot `tx.wake_after(PROGRESS_SHOW_DELAY)`.
  - In `AppState::poll()`: if `active_op` is still active with `!progress_visible` and `started_at.elapsed() >= PROGRESS_SHOW_DELAY`, set `progress_visible = true` and return `true` (never scheduling another `wake_after`).
- On the worker thread:
  - Keep a local `last_emit: Option<Instant>` and `batch_started_at: Instant`.
  - Emit a progress update via `handle.update_if` ONLY when `batch_started_at.elapsed() >= PROGRESS_SHOW_DELAY` AND (`last_emit.is_none()` OR `last_emit.elapsed() >= PROGRESS_EMIT_INTERVAL`).
  - Inside `AppState::apply_op_progress(op_id, progress)`: verify `active_op.op_id == op_id`; if matched, update `live_progress` and ensure `progress_visible = true` (returning `true` to redraw). If stale (`op_id` mismatch or `active_op` already finished), return `false` (no redraw).
- Once the operation completes or is cancelled, `active_op` becomes `None`. Zero timers remain active; settled windows produce zero idle redraws.

### 6. Escape Key Precedence & Status Bar UI Layout
- **Keyboard precedence** in `src/app/input.rs`:
  1. `pending_conflict` (existing — `Esc` cancels conflict banner)
  2. `terminal_picker` / `bookmarks_popover` (existing — `Esc` closes popover)
  3. Active cancellable `active_op` (`Key::Escape` with no modifiers) → calls `self.cancel_active_op()` (sets `cancel_flag`, marks `cancelling = true`, updates status summary to `Cancelling…`, consumes key)
  4. Existing `Esc` handlers (Quick Look preview, multi-selection, quick filter, type-ahead).
- **Status bar layout** (`src/ui/mod.rs`, preserving `theme::STATUSBAR_HEIGHT = 28.0`):
  - When `active_op` has `progress_visible == true`:
    - Left (`grow(1.0)`): `status-summary` formatted with active verb, optional `current/total`, entry name, percentage and formatted bytes (or `Cancelling…`).
    - Right: compact progress track (`key("op-progress-track")`, `w(110.0)`, `h(6.0)`, `radius(3.0)`, `fill(p.border_subtle)`) containing an inner bar (`key("op-progress-fill")`, `fill(p.active_accent)`, proportional width `0..=110.0` for determinate or centered subtle `36.0 px` static segment for indeterminate) + compact `Cancel` pill button (`key("op-cancel-btn")`, `h(20.0)`, `px(8.0)`, label `"Cancel (Esc)"`, disabled once `cancelling == true`).
  - When `progress_visible == false`: renders the standard status bar unchanged (no layout jump, no flicker).

## Risks / Trade-offs

- **[Risk] Slow SMB/network syscall blocks inside a single `read()` or `write()` call** → Mitigation: `256 KiB` chunks keep blocking windows small for responsive cancellation; `Cancelling…` feedback shows immediately upon click/`Esc` so the UI stays responsive while the current syscall returns.
- **[Risk] Pre-scan on a directory with hundreds of thousands of tiny files delays the start of copying** → Mitigation: Hard caps (`50,000` entries or `400 ms` wall-clock) plus cancellation checks on every entry guarantee transfers always start promptly and fall back cleanly to indeterminate progress.
- **[Risk] Cross-volume move cancelled after copying finished but during `remove_entry(src)`** → Mitigation: Re-check `control.is_cancelled()` immediately before `remove_entry(src)`; if cancelled there, remove `dst` and keep `src` intact. Once `remove_entry(src)` begins, let cleanup finish cleanly rather than leaving half-deleted source trees.
- **[Risk] Stale worker progress callback arrives after `finish_op_outcome` clears `active_op`** → Mitigation: Monotonic `op_id` guard in `apply_op_progress` discards any stale callback with `return false` (zero redraw).
