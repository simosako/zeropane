# Rune Fork & Custom Patch Tracker

This document tracks every custom patch carried on [`simosako/rune`](https://github.com/simosako/rune) on top of upstream [`anomalyco/rune`](https://github.com/anomalyco/rune), why it exists, which upstream issues/PRs track it, and how to retire each patch when upstream resolves it.

> **Policy**: Minimize fork divergence. Work around issues in `zeropane` whenever possible, and only patch Rune for runtime-internal bugs or macOS AppKit/FFI boundaries inaccessible from app code. Because `anomalyco/rune` generally does not accept external PRs, report missing behavior or bugs as upstream GitHub issues (if no duplicate exists) and drop our corresponding fork commit as soon as upstream ships a fix.

---

## Current Pin

- **Pinned repository**: `https://github.com/simosako/rune`
- **Pinned branch**: `fix/release-hidden-layout-rehydrate`
- **Pinned `rev`**: `cf087c851089ccf917f06abc00e52ad65081e5ac`
- **Upstream base (`anomalyco/rune` `dev`)**: `fe9b5cfd5409a32d66958d3ecad4645197ae2c75`
- **Required `[patch.crates-io]` overrides in `Cargo.toml`**: None (always re-check Rune's root `Cargo.toml` on any upstream bump because Cargo does not inherit `[patch.crates-io]` from Git dependencies).
- **Disabled upstream feature workaround**: `retained-paint` is intentionally omitted from `Cargo.toml` due to an upstream `PaintKeep` `fast_clean_own` debug assertion bug on `fe9b5cfd` with virtual lists; re-test when bumping upstream `dev`.

---

## Active Fork Patches (Stacked on `fe9b5cfd54`)

| # | Fork Commit | Branch | Status | Upstream Tracking | Drop Condition |
| --- | --- | --- | --- | --- | --- |
| 1 | `0dce7be71e94fc38451b40a509df0f80c21e16f3` | `feat/macos-drop-feedback` | Active | Issue [#11989](https://github.com/anomalyco/rune/issues/11989) (OPEN) | Upstream macOS `drop.rs` forwards live `Mods`, `draggingSourceOperationMask`, and `DropFeedback` |
| 2 | `ab4a988524ca388643fd1e42707ea52412e74c68` | `feat/macos-standard-menu-validation` | Active | Issue [#12117](https://github.com/anomalyco/rune/issues/12117) (OPEN) | Upstream `RuneView` implements `validateMenuItem:` for standard Edit Undo/Redo with text-focus + app override API |
| 3 | `cf087c851089ccf917f06abc00e52ad65081e5ac` | `fix/release-hidden-layout-rehydrate` | Active | Issue [#11902](https://github.com/anomalyco/rune/issues/11902) (OPEN), PR [#11905](https://github.com/anomalyco/rune/pull/11905) (OPEN) | Upstream fixes `LayoutStore` slot rehydration after `RuntimeCore::release_hidden` |

---

### Patch 1: macOS File Drop Live Modifiers, Source Masks, and `DropFeedback`
- **Commit**: [`0dce7be71e`](https://github.com/simosako/rune/commit/0dce7be71e94fc38451b40a509df0f80c21e16f3) (`feat/macos-drop-feedback`)
- **Upstream Issue**: [`anomalyco/rune#11989`](https://github.com/anomalyco/rune/issues/11989)
- **Why**: Upstream `crates/rune-host/src/platform/macos/drop.rs` treated all macOS external file drops as Copy-only and did not forward live modifier keys (`⌥` / `⌘`), `draggingSourceOperationMask`, or runtime `DropFeedback` to `NSDragOperation` / `prepareForDragOperation:`. Required for Finder-compatible `Finder → zeropane` Move/Copy negotiation and live cursor badges.
- **Touched Rune files**:
  - `crates/rune-host/src/platform/macos/drop.rs`
  - `crates/rune/src/platform/macos/drop_tests.rs`
- **`zeropane` integration points**:
  - `src/app/drag_drop.rs` (`handle_window_file_drag`, `resolved_external_drop_kind`)
  - `src/ui/tests.rs` (`headless_external_drop_in_feedback_live_modifiers_same_folder_and_move_copy`)
- **Retirement check**: Once `#11989` is fixed upstream, drop this commit on rebase and verify external drag-in with Finder (same-volume Move, cross-volume Copy, live `⌥` / `⌘` cursor badge toggle, same-folder Move refusal, and Screenshot Copy-only drop).

### Patch 2: macOS Standard Edit Undo/Redo `validateMenuItem:` Validation
- **Commit**: [`ab4a988524`](https://github.com/simosako/rune/commit/ab4a988524ca388643fd1e42707ea52412e74c68) (`feat/macos-standard-menu-validation`)
- **Upstream Issue**: [`anomalyco/rune#12117`](https://github.com/anomalyco/rune/issues/12117)
- **Why**: Upstream `RuneView` handled `undo:` / `redo:` actions without implementing `validateMenuItem:`, leaving `Edit -> Undo` and `Edit -> Redo` permanently enabled with static titles. Adds `validateMenuItem:` validating from focused `TextEdit` undo state first, plus `AppHandle::set_standard_undo_state(Option<StandardUndoState>)` for app-level Undo/Redo enablement and Finder-style titles (`Undo Move "notes.md"`).
- **Touched Rune files**:
  - `crates/rune-host/src/app/menu.rs`, `crates/rune-host/src/input/host_events/ime.rs`
  - `crates/rune-runtime/src/runtime/input/{api.rs,keys/focused.rs}`
  - `crates/rune-shell/src/native_menu/{mod.rs,default_macos.rs,standard.rs,standard_macos.rs}`
  - `crates/rune-window/src/{macos/{hooks.rs,tests.rs,view.rs,window.rs},platform/macos.rs}`
  - `crates/rune/src/lib.rs`
- **`zeropane` integration points**:
  - `src/app/operations.rs` (`standard_undo_state`, `sync_standard_undo_menu`)
  - `src/app/tests/operations.rs` (`standard_undo_state` unit tests)
- **Retirement check**: Once `#12117` is resolved upstream, drop this commit and adapt `sync_standard_undo_menu` if upstream introduces a different public API name.

### Patch 3: `LayoutStore` Slot Rehydration After `RuntimeCore::release_hidden`
- **Commit**: [`cf087c8510`](https://github.com/simosako/rune/commit/cf087c851089ccf917f06abc00e52ad65081e5ac) (`fix/release-hidden-layout-rehydrate`)
- **Upstream Tracking**: [`anomalyco/rune#11902`](https://github.com/anomalyco/rune/issues/11902), PR [`anomalyco/rune#11905`](https://github.com/anomalyco/rune/pull/11905)
- **Why**: With `App::keep_running().release_gpu_when_closed()`, pressing `⌘W` calls `RuntimeCore::release_hidden()`, which replaced `commit.layout` with `LayoutEngine::with_capacity(0)` while keeping sparse `TreeState` slots intact. The next committing pass (`hidden_wake` on close or window reopen) panicked in debug builds at `enter.rs:292` (`assertion failed: old_slot.is_none_or(|os| os == me)`) and failed to retire removed nodes. Adds `LayoutStore::restore_released_slots` invoked lazily in `Measurement::take_or_alloc_layout`.
- **Touched Rune files**:
  - `crates/rune-layout/src/store/lifecycle.rs`, `crates/rune-layout/tests/eg2_slot_lifecycle.rs`
  - `crates/rune-runtime/src/runtime/commit/measurement.rs`, `crates/rune-runtime/src/runtime/rest.rs`
- **`zeropane` integration points**:
  - `src/main.rs` (`App::keep_running().release_gpu_when_closed()`)
  - `src/ui/tests.rs` (`release_hidden_recommit_after_file_ops_does_not_panic`)
- **Retirement check**: Once `#11902` is closed and merged on upstream `dev`, drop this commit and confirm `release_hidden_recommit_after_file_ops_does_not_panic` plus manual `cargo run` → file ops → `⌘W` → Dock reopen pass cleanly.

---

## Upstream Sync & Patch Retirement Checklist

1. **Check upstream issue status**:
   ```bash
   gh issue view 11902 -R anomalyco/rune --json state,title
   gh issue view 11989 -R anomalyco/rune --json state,title
   gh issue view 12117 -R anomalyco/rune --json state,title
   ```
2. **Fetch upstream `origin/dev`** in the local Rune checkout and inspect commits since the previous upstream base.
3. **Rebase only still-needed patches** onto the new `origin/dev` (dropping any patch now solved upstream) and push to `simosako/rune`.
   - When **zero** custom patches remain, switch `Cargo.toml` directly back to `https://github.com/anomalyco/rune` at the pinned upstream `rev`.
4. **Check `[patch.crates-io]`** in Rune's root `Cargo.toml` and mirror any required entries in `zeropane/Cargo.toml`.
5. **Re-test `retained-paint`** if desired to check whether the `PaintKeep` `fast_clean_own` bug has been fixed upstream.
6. **Update `Cargo.toml`, `Cargo.lock`, and this file**, then run full verification:
   ```bash
   cargo fmt --check
   cargo clippy --all-targets -- -D warnings
   cargo clippy --features devtools --all-targets -- -D warnings
   cargo test
   ```
7. **Manual macOS smoke check**: Run `cargo run`, test file copy/move + Undo/Redo (`Edit` menu validation) + Finder drag-in/out + `⌘W` close & Dock reopen.
