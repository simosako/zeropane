# Proposal

## Why

External drag-and-drop between zeropane and macOS Finder is currently restricted to Copy-only in both directions because Rune's macOS drop destination (`crates/rune-host/src/platform/macos/drop.rs`) always advertises `NSDragOperation::Copy` and does not forward live modifier keys, source operation masks, or runtime `DropFeedback` for file drags. As a native Finder alternative, zeropane should match standard macOS Finder drag-and-drop semantics—defaulting to Move on the same volume, Copy across volumes, and supporting live `⌥ Option` (Copy), `⌘ Command` (Move), and `⌥⌘` (Link/Alias on drag-out) overrides in both directions with matching native macOS cursor badges.

## What Changes

- **macOS Rune drop-in patch (public fork of `anomalyco/rune` pinned by commit SHA)**:
  - Wire `crates/rune-host/src/platform/macos/drop.rs` to forward `draggingSourceOperationMask` (`DragOperations`) and live `[NSEvent modifierFlags]` (`Mods`) via `FileStep::{EnterWith, MoveWith, DropWith}`, honor `DropFeedback` returned by `set_feedback()` in `draggingEntered:` / `draggingUpdated:` / `prepareForDragOperation:`, and keep staged file promises / image drops safely Copy-only.
  - Maintain the patch as a clean, minimal, upstream-PR-ready commit on top of `fe9b5cfd5409a32d66958d3ecad4645197ae2c75` in a public GitHub fork (`https://github.com/simosako/rune`), referenced by immutable 40-char commit SHA in `Cargo.toml` and `Cargo.lock` so CI and release builds remain reproducible and reverting to upstream after merge is a one-line URL/rev swap.
- **Finder-compatible external drag-out (`zeropane → Finder`)**:
  - Enable `DragOperation::Move` (`.allow_move()`) and `DragOperation::Link` (`.allow(DragOperation::Link)`) alongside `DragOperation::Copy` on `DragItem` built in `AppState::build_row_drag_out_item`.
  - Allow Finder to negotiate standard macOS defaults natively: same-volume Move (no `+` badge), cross-volume Copy (`+` badge), `⌥ Option` Copy, `⌘ Command` Move, and `⌥⌘` Alias/Link, while preserving zeropane's existing non-destructive `end_external_drag_out` pane/Quick Look refresh on `DragOutcome::Moved`.
- **Finder-compatible external drop-in (`Finder → zeropane`)**:
  - Resolve external real-file drops (`public.file-url` absolute paths) using the same Finder volume and modifier rules as in-app drag-and-drop (`resolve_drag_transfer_kind` constrained by source `DragOperations`): same-volume Move by default, cross-volume Copy by default, `⌥ Option` forces Copy, `⌘ Command` forces Move, and `⌥+⌘` resolves safely to Copy.
  - Keep macOS-staged file promises and image drops (e.g., Screenshot thumbnails, Photos, browser drags, or non-absolute hover stand-ins / ephemeral staging paths) strictly Copy-only with the Copy (`+`) cursor badge.
  - Probe external drag source volume ID (`dev_id`) off the UI thread once per drag session, defaulting safely to Copy until the probe completes so slow or unreachable network mounts can never block the UI thread.
  - Wire Rune's `El::drop_feedback` and `El::on_drop_move` on all external drop targets so AppKit cursor feedback (`Move` without `+` vs `Copy` with `+` vs refused `None`) and zeropane's status bar (`Move` vs `Copy`, plus modifier hints) stay synchronized live as the pointer or modifiers change.
  - Refuse same-parent external Move drops (matching Finder's no-op behavior when dropping into the same folder without `⌥`), while continuing to accept same-parent external Copy drops (`⌥` held) via the non-overwrite inline conflict banner (`Keep Both` / `Cancel`).

## Capabilities

### New Capabilities
<!-- None; this change refines existing external drag-and-drop requirements under `file-operations`. -->

### Modified Capabilities
- `file-operations`: Update external drop-in, external drop-in target guards/hover feedback, and external drag-out requirements from Copy-only to Finder-compatible bidirectional Move/Copy/Link resolution with live modifier and volume-aware native cursor feedback and safe Copy-only handling for staged promises/images.

## Impact

- **External dependency**: `Cargo.toml` and `Cargo.lock` point `rune`, `rune-highlights`, and `rune-kit-core` to an immutable commit SHA on the public `simosako/rune` fork carrying the minimal macOS `drop.rs` patch (until merged upstream into `anomalyco/rune`).
- **Application code**: `src/app.rs` (external drag-out `DragItem`, async `source_dev_id` probe, external drop operation resolution, same-parent Move vs Copy validation, live modifier/hover state), `src/ui.rs` (`El::drop_feedback`, `El::on_drop_move`, `on_drop_files`, status bar summary and hints), and `src/main.rs` (snapshot scene/wiring updates if needed).
- **Tests & verification**: Unit tests in `src/app.rs`, headless Rune drop-in tests in `src/ui.rs`, Rune unit tests in the fork for `platform/macos/drop.rs`, plus live macOS Finder ↔ zeropane verification.
- **No new crates, no `unsafe` code in zeropane** (`#![forbid(unsafe_code)]` remains intact), and **zero idle CPU/GPU overhead**.
