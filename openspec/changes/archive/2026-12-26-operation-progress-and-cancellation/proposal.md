# Proposal

## Why

Large cross-volume copies, network-share transfers, and deep directory copies in **zeropane** currently show only a static text notice (e.g., `Copying "archive.iso"…`) with no byte/item progress and no way to abort once a transfer is running. Adding throttled progress reporting and safe mid-transfer cancellation gives users immediate confidence and control over slow operations while keeping fast same-volume APFS clones and atomic renames completely flicker-free and zero-cost at rest.

## What Changes

- **Throttled off-thread progress reporting (`src/ops.rs`, `src/app/operations.rs`)**:
  - Replace monolithic `std::fs::copy` fallback calls with a cancellable, chunked byte-copy loop (`256 KiB` chunks) while preserving macOS APFS `clonefile(2)` fast cloning on same-volume regular files.
  - Run a bounded, cancellable pre-scan for total bytes (instant `symlink_metadata` for regular files; bounded walk capped by entry count and wall-clock budget for directories, seamlessly falling back to indeterminate byte/file counts for massive trees).
  - Emit throttled progress snapshots (at most every `100 ms`, suppressed for the first `200 ms`) off the UI thread via `AppHandle::update_if`, tracking batch-wide and current-item byte/item counts.
- **Cooperative mid-transfer cancellation with safe partial-artifact cleanup**:
  - Introduce a reusable `Arc<AtomicBool>` cancellation token shared between `AppState::active_op` and worker threads (designed to be reused by upcoming `.zip` compress/extract workflows).
  - Support cancelling active copy/move transfers via `Esc` (when no higher-priority modal conflict banner or popover is open) or clicking the status bar `Cancel` button.
  - Check cancellation between chunks, directory entries, and queued batch steps; remove incomplete partial destination files/directories on cancel without ever removing the source on cross-volume move or damaging pre-existing destinations on staged `Overwrite`.
  - For cancelled multi-item batches, discard unstarted queued items, refresh affected panes for items that already completed, preserve already-completed non-overwritten moves on the undo stack, and display a concise cancellation summary.
- **Delayed, compact status-bar progress indicator (`src/ui/mod.rs`, `src/app/mod.rs`)**:
  - Delay rendering the visual progress bar and `Cancel` button by `200 ms` via a single one-shot `tx.wake_after` check in `AppState::poll` so fast APFS clones and atomic renames never flicker and settled windows keep zero idle redraws.
  - Display determinate progress (percentage, formatted bytes transferred / total, and compact rounded progress bar) or indeterminate progress (bytes + file count with a static subtle accent segment, zero continuous GPU animation) alongside a clickable `Cancel` (`[Esc]`) button inside the existing bottom status bar height.
  - Add a deterministic `op-progress` devtools scene for headless layout/visual verification.

## Capabilities

### New Capabilities
*(None — this change extends the existing `file-operations` and `dual-pane-workspace` capabilities.)*

### Modified Capabilities
- `file-operations`: Add throttled off-thread byte/item progress reporting and cooperative mid-transfer cancellation with safe partial-artifact cleanup across single and batch copy/move workflows (while preserving APFS fast cloning, staged overwrite safety, and undo history for completed batch moves).
- `dual-pane-workspace`: Extend the bottom status bar to render a delayed (`200 ms`), compact progress indicator (determinate or indeterminate) and clickable `Cancel` button during long-running file transfers while keeping fast operations flicker-free and settled windows free of idle redraws.

## Impact

- **Code**: `src/ops.rs` (chunked cancellable copy/move, bounded pre-scan, progress callback, `OpOutcome::Cancelled`), `src/app/mod.rs` (one-shot delayed progress reveal in `poll`), `src/app/operations.rs` (`ActiveOp` cancellation/progress state, throttled update ingestion, cancel request & completion handling), `src/app/input.rs` (`Esc` cancellation precedence), `src/ui/mod.rs` (status bar progress track + `Cancel` button), `src/main.rs` (`op-progress` devtools scene), and unit/UI tests across `src/ops.rs`, `src/app/tests/operations.rs`, and `src/ui/tests.rs`.
- **Dependencies**: Zero new crate dependencies (pure Rust `std::sync::atomic::AtomicBool`, `std::io::{Read, Write}`, and existing Rune `AppHandle::update_if` / `tx.wake_after`).
- **Performance & Resources**: Zero idle CPU/GPU cost (no repeating timers or animations); same-volume APFS `clonefile(2)` remains an O(1) syscall; progress updates are rate-limited to <= 10/sec and suppressed for operations completing under `200 ms`.
