# Tasks

## 1. Core Swap Panes & Match Opposite Pane Actions

- [x] 1.1 Implement `AppState::swap_panes(&mut self, tx: &mut Tx) -> bool` in `src/app/navigation.rs` with zero-I/O `std::mem::swap` for `left`/`right`, `left_filter_edit`/`right_filter_edit`, `last_local_dirs`, and `deferred_watch_refresh`, physical-side active focus retention, Quick Look teardown before swapping, in-flight `pane_size_jobs` cancellation and `pane_load_cancel` fencing/re-dispatch, `ActiveOp` `source_pane` flipping, Rune scroll-offset synchronization, FSEvents watcher resync, and `flush_persisted_state()`, and verify with unit tests covering Local/SSH/`.zip` panes, Quick Look closure, physical-side focus, preserved scroll/sort/filter/history/sizes, and in-flight job fencing.
- [x] 1.2 Implement `AppState::match_opposite_pane(&mut self, tx: &mut Tx) -> bool` in `src/app/navigation.rs` reusing `navigate_pane` to match the opposite pane to `self.active_pane().cwd` (`Local`, `SSH`, or `.zip`), closing Quick Look first, preserving active focus, recording opposite-pane Back history, preserving opposite-pane sort order, selecting the active non-parent entry name when present, and no-oping cleanly when already matched or when the active pane is in `PaneLoadState::Error(_)`, and verify with unit tests covering Local/SSH/`.zip`, Quick Look closure, already-matched no-op, error guard, history stack, and sort preservation.

## 2. Keyboard Routing, Modal Precedence, and macOS View Menu

- [x] 2.1 Wire `⌘U` (Swap Panes) and `⇧⌘U` (Match Opposite Pane) into `AppState::on_key_capture` in `src/app/input.rs` using `is_letter_key(&ev.key, tx.key_base(), 'u')`, guard modal banners (`handle_conflict_key` / `handle_remote_delete_key`) and closed standby so layout shortcuts never bypass active confirmation banners or focused inline text inputs, and verify with unit and headless Rune keyboard tests covering normal browsing, focused `TextEdit` precedence, popover dismissal, and modal banner blocking.
- [x] 2.2 Add `Swap Panes` (`cmd+u`, `keys_first`) and `Match Opposite Pane` (`cmd+shift+u`, `keys_first`) after a separator in the `View` menu inside `src/menu.rs`, update `src/menu.rs` unit tests to assert menu placement, `keys_first`, shortcut strings, and unique IDs, and document the new shortcuts in `README.md` (verifying `cargo test menu::tests` passes and `README.md` accurately lists `⌘U` and `⇧⌘U`).

## 3. Quality & Headless Integration Verification

- [x] 3.1 Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test`, plus a headless Rune verification check (`cargo run --features devtools -- --scene default --tree /tmp/zeropane-tree.json` or equivalent headless runtime check), confirming zero warnings, zero regressions, and clean build output.
