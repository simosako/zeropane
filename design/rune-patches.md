# Rune Fork & Custom Patch Tracker

This document tracks every custom patch carried on [`simosako/rune`](https://github.com/simosako/rune) on top of upstream [`anomalyco/rune`](https://github.com/anomalyco/rune), why it exists, which upstream issues/PRs track it, and how to retire each patch when upstream resolves it.

> **Policy**: Minimize fork divergence. Work around issues in `zeropane` whenever possible, and only patch Rune for runtime-internal bugs or macOS AppKit/FFI boundaries inaccessible from app code. Because `anomalyco/rune` generally does not accept external PRs, report missing behavior or bugs as upstream GitHub issues (if no duplicate exists) and drop our corresponding fork commit as soon as upstream ships a fix.

---

## Current Pin

- **Pinned repository**: `https://github.com/anomalyco/rune` (direct upstream — no custom fork patches active)
- **Pinned branch**: `dev`
- **Pinned `rev`**: `46d482a99c575cacd11a435662526dd2b35d618f`
- **Required `[patch.crates-io]` overrides in `Cargo.toml`**: None (always re-check Rune's root `Cargo.toml` on any upstream bump because Cargo does not inherit `[patch.crates-io]` from Git dependencies).
- **Disabled upstream features**: None (`retained-paint` was re-enabled after upstream fixed the `PaintKeep` `fast_clean_own` virtual-list bug in `971740b059` / `#11867`).

---

## Active Fork Patches

None. All previously carried custom patches have been resolved upstream and retired.

---

## Retired Fork Patches

Retired branches remain on `simosako/rune` (remote only) so historical `zeropane` commits continue to resolve cleanly.

| Former Fork Commit | Former Branch | Upstream Resolution | Retired On |
| --- | --- | --- | --- |
| `0e22b731c6521bc8efac85e64e2c018b32cf021e` | `feat/macos-standard-menu-validation` | Issue [#12117](https://github.com/anomalyco/rune/issues/12117) closed by PR [#12684](https://github.com/anomalyco/rune/pull/12684) (`5221d96dbb`) | `46d482a99c` |
| `0dce7be71e94fc38451b40a509df0f80c21e16f3` | `feat/macos-drop-feedback` | Issue [#11989](https://github.com/anomalyco/rune/issues/11989) closed by PR [#12474](https://github.com/anomalyco/rune/pull/12474) (`4a6bf8bfcb`) | `611e6fb189` |
| `cf087c851089ccf917f06abc00e52ad65081e5ac` | `fix/release-hidden-layout-rehydrate` | Issue [#11902](https://github.com/anomalyco/rune/issues/11902) closed by PR [#11905](https://github.com/anomalyco/rune/pull/11905) (`8601abf754`) | `611e6fb189` |

---

## Upstream Sync & Patch Retirement Checklist

1. **Check upstream status & latest `dev` commit**:
   ```bash
   gh api repos/anomalyco/rune/commits/dev --jq '{sha, date: .commit.committer.date, message: (.commit.message | split("\n")[0])}'
   ```
2. **If any active fork patches exist**: Fetch upstream `origin/dev` in the local Rune checkout, rebase only still-needed patches onto `origin/dev`, and push to `simosako/rune`. When **zero** custom patches remain, pin `Cargo.toml` directly to `https://github.com/anomalyco/rune` at the immutable 40-char upstream `rev`.
3. **Check `[patch.crates-io]`** in Rune's root `Cargo.toml` and mirror any required entries in `zeropane/Cargo.toml`.
4. **Update `Cargo.toml`, `Cargo.lock`, and this file**, then run full verification:
   ```bash
   cargo fmt --check
   cargo clippy --all-targets -- -D warnings
   cargo clippy --features devtools --all-targets -- -D warnings
   cargo test
   ```
5. **Manual macOS smoke check**: Run `cargo run`, test file copy/move + Undo/Redo (`Edit` menu validation) + Finder drag-in/out + `⌘W` close & Dock reopen.
