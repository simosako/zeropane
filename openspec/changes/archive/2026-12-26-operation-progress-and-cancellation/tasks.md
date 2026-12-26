# Tasks

## 1. Cancellable Transfer Engine & Progress Reporting (`src/ops.rs`)

- [x] 1.1 Add reusable `TransferControl` (`Arc<AtomicBool>`), `TransferProgress`, `OpOutcome::Cancelled`, and internal `TransferError` types in `src/ops.rs`, keeping `execute_transfer` as a backwards-compatible wrapper and verifying existing `ops::tests` continue to pass (`cargo test ops::tests`).
- [x] 1.2 Implement bounded, cancellable pre-scan (`MAX_PRESCAN_ENTRIES = 50_000`, `MAX_PRESCAN_DURATION = 400 ms`) for regular files and directory trees, and replace the `std::fs::copy` fallback in `copy_regular_file_with` with a `256 KiB` chunked copy loop using a reusable buffer on `CopyContext` while preserving APFS `clonefile(2)` fast cloning and permission restoration; verify with unit tests covering chunked byte progress, APFS clone progress accounting, and bounded pre-scan fallback (`cargo test ops::tests`).
- [x] 1.3 Wire cooperative cancellation and safe partial-artifact cleanup through fresh copy, cross-volume move (including pre-remove cancel check so `src` is never deleted after cancel), and staged `Overwrite` (staging cross-volume moves into `.zeropane-stage` before swapping `target`); verify with unit tests covering fresh copy cancel cleanup, cross-volume move cancel source preservation, and overwrite cancel target preservation (`cargo test ops::tests`).

## 2. Application State, Delayed Reveal, & Cancellation Orchestration (`src/app/`)

- [x] 2.1 Extend `ActiveOp` and `BatchProgress` in `src/app/operations.rs` with monotonic `op_id`, `TransferControl`, batch-wide `started_at`, `progress_visible`, `cancelling`, and `LiveOpProgress`, plus one-shot `tx.wake_after(PROGRESS_SHOW_DELAY)` reveal in `AppState::poll` (`src/app/mod.rs`) and throttled worker emission (`PROGRESS_EMIT_INTERVAL = 100 ms`); verify with unit tests in `src/app/tests/operations.rs` covering delayed reveal suppression, stale `op_id` ignoring, and progress updates (`cargo test app::tests::operations`).
- [x] 2.2 Implement `AppState::cancel_active_op()`, `OpOutcome::Cancelled` handling in `finish_op_outcome` (discarding remaining queued items, refreshing affected panes, preserving already-completed non-overwritten moves on `undo_stack`, and formatting cancellation summaries), and `Escape` key precedence in `src/app/input.rs` (after conflict banner and modal popovers); verify with unit tests in `src/app/tests/operations.rs` and `src/app/tests/external_and_input.rs` (`cargo test app::tests`).

## 3. Status Bar Progress Indicator & Cancel Control (`src/ui/`, `src/main.rs`)

- [x] 3.1 Update `status_bar` and `format_status_summary` in `src/ui/mod.rs` to render the delayed compact progress track (`op-progress-track` / `op-progress-fill` for determinate and static indeterminate states), formatted byte/percentage/batch summary, and clickable `Cancel` (`op-cancel-btn`) button inside `STATUSBAR_HEIGHT`, reverting cleanly when hidden or settled; add headless UI tests in `src/ui/tests.rs` covering hidden-before-delay, determinate, indeterminate, `Cancel` click, `Escape` cancel, and zero-idle-redraw settlement (`cargo test ui::tests`).
- [x] 3.2 Add deterministic `op-progress` devtools scene in `src/main.rs` and verify visual layout and widget hierarchy headlessly via `cargo run --features devtools -- --scene op-progress --tree` and `--snap`.

## 4. End-to-End Verification

- [x] 4.1 Run full validation suite (`cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo clippy --features devtools --all-targets -- -D warnings`, `cargo test`) and update `README.md` if shortcuts/status behaviors warrant noting.

## Workflow follow-up

- Sync and archive `operation-progress-and-cancellation` once implementation and review are complete.
