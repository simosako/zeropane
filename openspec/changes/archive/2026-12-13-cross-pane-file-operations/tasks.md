# Tasks

## 1. Dependency Setup and File Operations Engine

- [x] 1.1 Add `trash = "5"` to `Cargo.toml` and verify `cargo check` resolves dependencies cleanly while preserving `#![forbid(unsafe_code)]` and `rune check` pin parity.
- [x] 1.2 Create `src/ops.rs` with transfer types (`TransferKind`, `ConflictResolution`, `TransferItem`, `OpOutcome`), pre-flight validation (missing source, same-directory move no-op, self/descendant directory guard), macOS-style unique sibling naming (`KeepBoth` preserving extensions and `.app` suffixes), recursive symlink- and permission-preserving copy, atomic-rename-with-cross-device-fallback move, staged safe overwrite, and macOS `NSFileManager` Trash execution (`DeleteMethod::NsFileManager`), and verify with `cargo test ops::` covering files, nested directories, symlinks, `.app` bundles, unique naming, conflicts, same-path guard, and error cases.

## 2. Pane Refresh and Application State Orchestration

- [x] 2.1 Extend `src/pane.rs` with in-place reload support (`begin_refresh`) that keeps existing rows visible until reload finishes and preserves cursor proximity (selecting a target name or clamping the prior index), and verify with `cargo test pane::`.
- [x] 2.2 Wire cross-pane and clipboard file operations in `src/app.rs`: handle `F5` (copy), `F6` (move), `F8` and `⌘⌫` (immediate Trash), `⌘C` (`Tx::copy_rich` with `ClipboardContent::with_files`), `⌘V` (clipboard copy), and `⌥⌘V` (clipboard move using both `Key::Command('v')` and `tx.key_base()`), enforce single-active-operation busy guarding, route conflict prompt keys (`Return`/`K`, `O`, `Escape`) while preserving `⌘Q`/`⌘W`/`⌘M`/`⌘H`, spawn off-thread worker tasks, refresh affected panes, and synchronize open Quick Look previews when a previewed item is moved or trashed; verify with `cargo test app::` including headless `MemoryClipboard` tests.

## 3. Conflict Banner UI, Status Bar Hints, and Headless Scenes

- [x] 3.1 Add conflict confirmation banner colors/tokens in `src/theme.rs` and implement the inline conflict banner UI (`Keep Both`, conditional `Overwrite`, `Cancel`) plus updated bottom status bar shortcut hints (`[Tab] Switch Pane`, `[Space] Quick Look`, `[F5] Copy`, `[F6] Move`, `[F8 / ⌘⌫] Trash`) in `src/ui.rs`, and verify with `cargo test ui::` exercising banner rendering, click/key resolution, and status bar hints.
- [x] 3.2 Register deterministic headless scenes (`conflict-banner`, `conflict-same-dir`) in `src/main.rs` and verify the application compiles cleanly with `cargo build`.

## 4. End-to-End Verification

- [x] 4.1 Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, and `rune check`, confirming zero warnings and all unit/UI tests passing.
- [x] 4.2 Run headless Rune verification (`--snap` and `--tree`) for `default`, `conflict-banner`, and `conflict-same-dir` scenes, inspect rendered PNG snapshots for layout alignment and text wrapping, confirm `at-rest frames 0` (zero idle redraws), and run `codegraph sync`.
