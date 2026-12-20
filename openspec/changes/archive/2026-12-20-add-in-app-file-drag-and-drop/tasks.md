# Tasks

## 1. Cached Volume Device IDs for Zero-I/O Resolution

- [x] 1.1 Extend `DirEntry` in `src/fs.rs` with `pub dev_id: Option<u64>` populated from existing off-thread `MetadataExt::dev()` lookups during `read_directory_entries` (returning `None` for synthetic `from_parts` entries unless set), and add a helper to read directory/parent `dev_id` off the UI thread; verify with unit tests in `src/fs.rs` that real directory listings populate `dev_id` on directory and parent rows.
- [x] 1.2 Store `pub dev_id: Option<u64>` and `pub parent_dev_id: Option<u64>` on `PaneState` in `src/pane.rs`, populated when background directory loads finish in `src/app.rs` without adding any UI-thread filesystem calls; verify with `cargo test` that pane reloads update `dev_id` and `parent_dev_id` accurately.

## 2. Shared Drag Payload, Target Validation, and Finder Move/Copy Planner

- [x] 2.1 Add `DragSourceItem`, `FileDragPayload`, `DropTarget`, `HoveredDropTarget`, `ActiveDragState`, and `active_mods: Mods` to `AppState` in `src/app.rs`, along with pure helpers `is_valid_drop_destination` (rejecting empty sources, same-directory destinations, self-drops, and descendant drops) and `resolve_drag_transfer_kind` (Finder rules: `⌥` → Copy, `⌘` → Move, cross-volume → Copy, same-volume → Move, `⌥+⌘` → Copy); verify with unit tests in `src/app.rs` covering all modifier, volume, self/descendant, and same-directory cases.
- [x] 2.2 Implement `AppState` drag lifecycle and dispatch methods (`build_row_drag_payload`, `begin_file_drag`, `update_drag_hover`, `end_file_drag`, `handle_file_drop`, `update_modifiers`, `enqueue_dropped_transfer`) honoring Finder multi-selection drag initiation, inactive-pane activation, busy/conflict/popover/inline-editor suppression guards, pane revision bumps, and routing drops through `start_transfer_queue`; verify with unit tests in `src/app.rs` covering single/batch drops, conflict banner handoff, cancellation, and busy-state guards.

## 3. UI Drag Sources, Drop Targets, Floating Preview, and Live Visual Feedback

- [x] 3.1 Add drag visual tokens (`drag_copy_badge_bg`, `drag_copy_badge_text`) to `Palette` in `src/theme.rs` and wire `.on_modifiers(AppState::update_modifiers)` in `src/main.rs`; verify `cargo check --all-targets` succeeds cleanly.
- [x] 3.2 Attach `El::on_drag_payload`, `El::drag_preview`, `El::on_payload_drag_start`, and `El::on_payload_drag_end` to real non-parent `entry_row` elements in `src/ui.rs`, dimming dragged source rows (`opacity(0.45)`) and rendering a compact pointer-following preview pill (icon, primary name, multi-item count badge when `> 1`, and live Copy `+` badge when resolved operation is Copy); verify with headless UI tests in `src/ui.rs` that short clicks/double-clicks/`⌘+Click`/`⇧+Click` remain unaffected while dragging past threshold activates the preview and dims source rows.
- [x] 3.3 Attach `El::accepts_payload`, `El::on_payload_hover`, and `El::on_payload_drop_as` to ready non-Quick-Look pane listing containers (`pane_content` / `virtual_entry_list`) and to `EntryKind::Directory` and `EntryKind::Parent` rows (excluding `EntryKind::File` and `EntryKind::AppBundle` rows) in `src/ui.rs`, rendering mutually exclusive drop highlights (row highlight supersedes pane border highlight) and contextual drag summary/hints in `status_bar`; verify with headless Rune pointer-drag tests in `src/ui.rs` covering opposite-pane drop, same-pane and opposite-pane subfolder drop, `..` parent drop, `.app` fallthrough/rejection, same-pane background rejection (with and without `⌥`), Quick Look rejection, live `⌥`/`⌘` modifier switching, and `Escape` cancellation.

## 4. Headless Visual Verification and Quality Gates

- [x] 4.1 Add a deterministic headless preview scene (e.g., `drag-drop`) in `src/main.rs` showcasing active multi-item drag dimming, hovered folder drop highlight, and drag status bar feedback, and verify layout and visual styling via `cargo run -- --scene drag-drop --tree` and `--snap`.
- [x] 4.2 Run full workspace verification (`cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`) and confirm all tests pass with zero warnings and `unsafe_code = "forbid"` preserved.

## Workflow follow-up

- Archive the change (`openspec archive`) after implementation and review are complete.
- Plan follow-up Change 2 for external OS drag-in (`El::on_drop_files`) and drag-out (`El::drag_out` handoff) building additively on the shared drop planner.
