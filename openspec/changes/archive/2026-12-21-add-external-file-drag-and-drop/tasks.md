# Tasks

## 1. External Drop-In State, Validation, and Dispatch (`src/app.rs`)

- [x] 1.1 Add `ExternalDropState` on `AppState`, implement pure lexical `is_valid_external_drop_destination`, `can_accept_external_drop`, `accepts_external_drop_target`, and unified `hovered_drop_target(&self) -> Option<&HoveredDropTarget>` (allowing same-parent external copies while rejecting empty sources, self/descendant directory drops, Quick Look panes, unready panes, and busy/conflict/popover/editing states), and verify with unit tests in `src/app.rs` (`cargo test external_drop_validation`).
- [x] 1.2 Implement `update_external_drop_hover`, `handle_window_file_drag`, `handle_external_file_drop`, and `enqueue_external_dropped_transfer` on `AppState` (bumping virtual row revisions only on hover transitions, activating the destination pane on drop, enqueueing `TransferKind::Copy` off-thread without clearing unrelated source selections, and routing same-parent drops to the non-overwrite conflict banner), and verify with unit tests in `src/app.rs` (`cargo test external_drop_lifecycle`).

## 2. External Drag-Out Handoff and Outcome Lifecycle (`src/app.rs`)

- [x] 2.1 Add `ExternalDragOutState` on `AppState`, implement `build_row_drag_out_item` (reading `active_drag.payload.items` first with fallback to `build_row_drag_payload`, adding all paths in display order via `DragItem::file`, offering Copy-only without `.allow_move()`, and keeping `within_app` disabled), extend `is_path_dragged` to cover `external_drag_out`, and verify with unit tests in `src/app.rs` (`cargo test drag_out_item`).
- [x] 2.2 Update `end_file_drag` to promote `PayloadDragOutcome::HandedOff` into `external_drag_out` while clearing in-app hover highlights, and implement `begin_external_drag_out` and `end_external_drag_out` (`DragOutcome::Moved` refreshes affected panes and synchronizes/closes Quick Look without deleting source files in zeropane and clears source multi-selection; `Copied`/`Linked` clears multi-selection and reports status; `Cancelled`/`NotAccepted`/`Escaped` restores dimming while preserving selection), and verify with unit tests in `src/app.rs` (`cargo test drag_out_lifecycle`).

## 3. UI Wiring, Headless Verification, and Documentation (`src/ui.rs`, `src/main.rs`, `README.md`)

- [x] 3.1 Wire `accepts_drag`, `on_drop_hover`, and `on_drop_files` onto both panes' listing containers (`DropTarget::Pane`), regular directory rows (`DropTarget::DirectoryRow`), and `..` rows (`DropTarget::ParentRow`) in `src/ui.rs` (leaving `.app` and regular file rows to fall through to the enclosing pane), unify drop highlight rendering via `hovered_drop_target()`, add `EXTERNAL_DROP_STATUS_HINTS` and external drop status summary formatting, hook `App::on_file_drag` in `src/main.rs`, and verify with headless Rune tests in `src/ui.rs` (`cargo test headless_external_drop_in`).
- [x] 3.2 Pair `drag_out`, `on_drag_start`, and `on_drag_end` alongside existing `on_drag_payload` on real entry rows (`entry.kind != EntryKind::Parent`) in `src/ui.rs`, and verify via headless Rune tests in `src/ui.rs` (`cargo test row_drag_source`) that clicks, double-clicks, modifier selection, in-app drag-and-drop, and `..` exclusion remain intact.
- [x] 3.3 Add the headless `--scene external-drop` fixture in `src/main.rs`, document external Finder/app drag-in (Copy) and drag-out (Copy) workflows in `README.md`, and verify the rendered hierarchy and screenshot with `cargo run -- --scene external-drop --tree <scratch>/external-drop.tree --snap <scratch>/external-drop.png`.

## 4. Integration Verification

- [x] 4.1 Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test --locked`, and `codegraph sync`, verifying zero formatting issues, zero Clippy warnings (`#![forbid(unsafe_code)]` preserved), and all unit and headless UI tests passing.

## Workflow follow-up

- Verify live macOS Finder and Desktop drag-in (Copy) and drag-out (Copy) manually after implementation.
- Archive the change (`openspec-archive-change`) once review and manual verification are satisfied.
