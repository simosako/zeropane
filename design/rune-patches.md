# Rune Fork & Custom Patch Tracker

This document tracks every custom patch carried on [`simosako/rune`](https://github.com/simosako/rune) on top of upstream [`anomalyco/rune`](https://github.com/anomalyco/rune), why it exists, which upstream issues/PRs track it, and how to retire each patch when upstream resolves it.

> **Policy**: Minimize fork divergence. Work around issues in `zeropane` whenever possible, and only patch Rune for runtime-internal bugs or macOS AppKit/FFI boundaries inaccessible from app code. Because `anomalyco/rune` generally does not accept external PRs, report missing behavior or bugs as upstream GitHub issues (if no duplicate exists) and drop our corresponding fork commit as soon as upstream ships a fix.

---

## Current Pin

- **Pinned repository**: `https://github.com/simosako/rune`
- **Pinned branch**: `feat/macos-standard-menu-validation`
- **Pinned `rev`**: `0e22b731c6521bc8efac85e64e2c018b32cf021e`
- **Upstream base (`anomalyco/rune` `dev`)**: `611e6fb1892d47e19a2e28ef8aeb07a188781c99`
- **Required `[patch.crates-io]` overrides in `Cargo.toml`**: None (always re-check Rune's root `Cargo.toml` on any upstream bump because Cargo does not inherit `[patch.crates-io]` from Git dependencies).
- **Disabled upstream feature**: `retained-paint` remains intentionally omitted from `Cargo.toml` for now (upstream shipped a fix for the `PaintKeep` `fast_clean_own` virtual-list bug in `971740b059` / `#11867`; re-enable only after dedicated testing).

---

## Active Fork Patches (Stacked on `611e6fb189`)

| # | Fork Commit | Branch | Status | Upstream Tracking | Drop Condition |
| --- | --- | --- | --- | --- | --- |
| 1 | `0e22b731c6521bc8efac85e64e2c018b32cf021e` | `feat/macos-standard-menu-validation` | Active | Issue [#12117](https://github.com/anomalyco/rune/issues/12117) (OPEN, `needs-design`) | Upstream `RuneView` implements `validateMenuItem:` for standard Edit Undo/Redo with text-focus + window/app override API |

---

### Patch 1: macOS Standard Edit Undo/Redo `validateMenuItem:` Validation
- **Commit**: [`0e22b731c6`](https://github.com/simosako/rune/commit/0e22b731c6521bc8efac85e64e2c018b32cf021e) (`feat/macos-standard-menu-validation`, rebased onto `611e6fb189`)
- **Upstream Issue**: [`anomalyco/rune#12117`](https://github.com/anomalyco/rune/issues/12117)
- **Why**: Upstream `RuneView` handles `undo:` / `redo:` actions without implementing `validateMenuItem:`, leaving `Edit -> Undo` and `Edit -> Redo` permanently enabled with static titles. Adds `validateMenuItem:` validating from focused `TextEdit` undo state first, plus `AppHandle::set_standard_undo_state(Option<StandardUndoState>)` for app-level Undo/Redo enablement and Finder-style titles (`Undo Move "notes.md"`).
- **Touched Rune files**:
  - `crates/rune-host/src/app/menu.rs`, `crates/rune-host/src/input/host_events/ime.rs`
  - `crates/rune-runtime/src/runtime/input/{api.rs,keys/focused.rs}`
  - `crates/rune-shell/src/native_menu/{mod.rs,default_macos.rs,standard.rs,standard_macos.rs}`
  - `crates/rune-window/src/{macos/{hooks.rs,tests.rs,view.rs,window.rs},platform/macos.rs}`
  - `crates/rune/src/lib.rs`
- **`zeropane` integration points**:
  - `src/app/operations.rs` (`standard_undo_state`, `sync_standard_undo_menu`)
  - `src/app/tests/operations.rs` (`standard_undo_state` unit tests)
- **Retirement check**: Once `#12117` is resolved upstream, drop this commit, switch `Cargo.toml` directly back to `https://github.com/anomalyco/rune`, and adapt `sync_standard_undo_menu` if upstream adopts the per-window `Tx` / `AppHandle` builder API discussed in `#12117`.

---

## Retired Fork Patches

Retired branches remain on `simosako/rune` (remote only) so historical `zeropane` commits continue to resolve cleanly.

| Former Fork Commit | Former Branch | Upstream Resolution | Retired On |
| --- | --- | --- | --- |
| `0dce7be71e94fc38451b40a509df0f80c21e16f3` | `feat/macos-drop-feedback` | Issue [#11989](https://github.com/anomalyco/rune/issues/11989) closed by PR [#12474](https://github.com/anomalyco/rune/pull/12474) (`4a6bf8bfcb`) | `611e6fb189` |
| `cf087c851089ccf917f06abc00e52ad65081e5ac` | `fix/release-hidden-layout-rehydrate` | Issue [#11902](https://github.com/anomalyco/rune/issues/11902) closed by PR [#11905](https://github.com/anomalyco/rune/pull/11905) (`8601abf754`) | `611e6fb189` |

---

## Upstream Sync & Patch Retirement Checklist

1. **Check upstream issue status**:
   ```bash
   gh issue view 12117 -R anomalyco/rune --json state,title
   ```
2. **Fetch upstream `origin/dev`** in the local Rune checkout and inspect commits since the previous upstream base.
3. **Rebase only still-needed patches** onto the new `origin/dev` (dropping any patch now solved upstream) and push to `simosako/rune`.
   - When **zero** custom patches remain, switch `Cargo.toml` directly back to `https://github.com/anomalyco/rune` at the pinned upstream `rev`.
4. **Check `[patch.crates-io]`** in Rune's root `Cargo.toml` and mirror any required entries in `zeropane/Cargo.toml`.
5. **Re-test `retained-paint`** if desired (upstream fixed `#11867` in `971740b059`).
6. **Update `Cargo.toml`, `Cargo.lock`, and this file**, then run full verification:
   ```bash
   cargo fmt --check
   cargo clippy --all-targets -- -D warnings
   cargo clippy --features devtools --all-targets -- -D warnings
   cargo test
   ```
7. **Manual macOS smoke check**: Run `cargo run`, test file copy/move + Undo/Redo (`Edit` menu validation) + Finder drag-in/out + `⌘W` close & Dock reopen.
