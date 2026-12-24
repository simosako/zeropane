# Tasks

## 1. Rune Public Fork macOS Drop-In Patch

- [x] 1.1 Fork `anomalyco/rune` at `fe9b5cfd5409a32d66958d3ecad4645197ae2c75` into public repository `https://github.com/simosako/rune` (branch `feat/macos-drop-feedback`) and verify the branch checks out cleanly at `fe9b5cfd`
- [x] 1.2 Patch `crates/rune-host/src/platform/macos/drop.rs` in the fork to read live `[NSEvent modifierFlags]` (`Mods`), map `draggingSourceOperationMask` (`COPY`, `MOVE | GENERIC`, `LINK`) to `DragOperations` (clamping ephemeral promise/image drags to `COPY`), emit coalesced `FileStep::{EnterWith, MoveWith, DropWith}`, store `DropFeedback` in `set_feedback()`, and map resolved `DropFeedback` to AppKit `NSDragOperation` in `draggingEntered:`, `draggingUpdated:`, and `prepareForDragOperation:`; verify `cargo test -p rune-host` / macOS drop unit tests pass in the fork
- [x] 1.3 Add unit tests in the Rune fork covering `NSDragOperation` ↔ `DragOperations` mapping, `DropFeedback` resolution (Move, Copy, Link, None/refused, ephemeral Copy-only clamping), `MoveWith` coalescing, and plain-text acceptance preservation; verify all new and existing macOS drop tests pass
- [x] 1.4 Push the clean upstream-PR-ready commit to `https://github.com/simosako/rune` and update `Cargo.toml` and `Cargo.lock` in zeropane to pin `rune`, `rune-highlights`, and `rune-kit-core` to that exact 40-char commit SHA (recording the fork reference in `AGENTS.md`); verify `cargo check --all-targets --locked` succeeds

## 2. Finder-Compatible External Drag-Out (`zeropane → Finder`)

- [x] 2.1 Update `AppState::build_row_drag_out_item` in `src/app.rs` to enable `.allow_move()` and `.allow(DragOperation::Link)` alongside default `Copy` while keeping `within_app` disabled, and verify unit tests in `src/app.rs` assert `allows_move()`, `allows_copy()`, `allows_link()`, and `!drops_within_app()` for both single-item and multi-selection drag-out items
- [x] 2.2 Verify `AppState::end_external_drag_out` handles `DragOutcome::Moved`, `Copied`, `Linked`, and `Cancelled`/`Escaped`/`NotAccepted` cleanly (pane refresh, Quick Look closure, selection clearing, and never unlinking source files in zeropane) with unit tests in `src/app.rs` passing

## 3. Finder-Compatible External Drop-In (`Finder → zeropane`)

- [x] 3.1 Add lexical ephemeral-path detection (`is_ephemeral_external_drop`), pure Finder-rule external transfer resolution (`resolve_external_drag_transfer_kind`), and operation-aware external destination validation (`is_valid_external_drop_destination(sources, dst_dir, kind)` rejecting same-parent Move while allowing same-parent Copy) in `src/app.rs`; verify comprehensive unit tests cover same-volume Move, cross-volume Copy, `⌥` Copy, `⌘` Move, `⌥+⌘` Copy, source-allowed clamping, ephemeral Copy-only forcing, pending/unknown `source_dev_id` safe Copy fallback, and same-parent/self/descendant guards
- [x] 3.2 Extend `ExternalDropState` and add off-thread one-shot `source_dev_id` probing in `src/app.rs` (triggered once per external drag session without UI-thread disk I/O, refreshing hover feedback and redrawing upon completion while ignoring stale drag IDs); verify unit tests confirm safe Copy default prior to probe completion and automatic Move promotion once same-volume `dev_id` arrives
- [x] 3.3 Update `AppState::handle_external_file_drop` and `enqueue_external_dropped_transfer` in `src/app.rs` to execute the resolved `TransferKind` (`Move` or `Copy`, honoring `tx.drop_operation()` for WYSIWYG consistency with cursor feedback while enforcing non-ephemeral safety), activate the destination pane, and route conflicts through the existing single/batch conflict banner; verify unit tests cover same-volume external Move, cross-volume / `⌥` external Copy, ephemeral Copy-only drop, same-parent Move refusal, and same-parent Copy conflict flow

## 4. UI Feedback, Live Modifiers, and Headless Verification

- [x] 4.1 Wire `El::drop_feedback` and `El::on_drop_move` alongside `accepts_drag`, `on_drop_hover`, and `on_drop_files` on pane listing containers (`DropTarget::Pane`) and directory / `..` rows (`DropTarget::DirectoryRow`, `DropTarget::ParentRow`) in `src/ui.rs` so native cursor operation feedback, exclusive single-target highlighting (including same-folder Move refusal vs `⌥` Copy acceptance), and status bar summary/hints (`Move` vs `Copy`, `[⌥] Copy  [⌘] Move  [Esc] Cancel` vs `[Esc] Cancel` for ephemeral drops) update live; verify headless Rune UI tests in `src/ui.rs` pass for hover feedback, live modifier switching, same-folder Move vs Copy, and external Move/Copy drops
- [x] 4.2 Update snapshot scenes in `src/main.rs` if needed for the updated `ExternalDropState` fields and verify `cargo run --features devtools -- --scene external-drop --snap ...` renders cleanly via visual inspection

## 5. Quality Gates & Live macOS Finder Verification

- [x] 5.1 Run full static and test verification (`cargo fmt --check`, `cargo clippy --bin zeropane -- -D warnings`, `cargo clippy --all-targets -- -D warnings`, `cargo test --locked`) and verify zero warnings and 100% passing tests
- [x] 5.2 Perform live macOS verification against Finder covering: `zeropane → Finder` same-volume Move (no `+`), cross-volume Copy (`+`), `⌥` Copy, `⌘` Move, `⌥⌘` Alias; `Finder → zeropane` same-volume Move (no `+`), cross-volume Copy (`+`), live `⌥`/`⌘` cursor and status bar toggling mid-hover, same-folder Move refusal vs `⌥` Copy conflict banner, Move conflict Cancel (confirming Finder does not delete source), and Screenshot/browser image drop staying Copy-only

## Workflow follow-up

- Open an upstream pull request against `anomalyco/rune` with the minimal `crates/rune-host/src/platform/macos/drop.rs` patch so zeropane can switch back from the fork once merged.
- Archive the change (`openspec-archive-change`) after implementation and live macOS verification are complete.
