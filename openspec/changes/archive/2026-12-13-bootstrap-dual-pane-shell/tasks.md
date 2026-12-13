# Tasks

## 1. Crate Bootstrap & Rune Pinning

- [x] 1.1 Create root `Cargo.toml` (`edition = "2024"`, binary crate `zeropane`) pinning `rune` and `[patch.crates-io]` (`winit`, `sctk-adwaita`, `parley_engine`, `wgpu-hal`, `naga`) to commit `cfb58d28f7ac4e3633835bc3104ff0ae0c290b81` with `#![forbid(unsafe_code)]` and lightweight dev/release profiles; verify with `cargo check` (and confirm zero `Patch ... was not used` warnings; update Rust toolchain if required by Rune).
- [x] 1.2 Create minimal entrypoint `src/main.rs` calling `rune::prewarm_gpu()` and launching a dark-themed macOS Rune `App` with native macOS menu items (`⌘Q`, `⌘W`, `⌘M`, `⌘H`, About); verify with `cargo check` and `rune check`.

## 2. Filesystem Listing & Metadata (`src/fs.rs`)

- [x] 2.1 Implement `DirEntry`, `EntryKind` (`Parent`, `Directory`, `AppBundle`, `File`), path `~` abbreviation, case-insensitive directories-first sorting, `.app` bundle detection, and `read_directory_entries` (gracefully handling unreadable entries/broken symlinks); verify with unit tests in `src/fs.rs` via `cargo test fs::`.
- [x] 2.2 Implement pure-Rust human-readable byte size formatting (`342 B`, `2.6 KB`, `1.4 MB`, `--` for directories) and relative/date modification timestamp formatting; verify with unit tests covering edge sizes and timestamps via `cargo test fs::`.

## 3. Dual-Pane State & Async Loading (`src/pane.rs`, `src/app.rs`)

- [x] 3.1 Implement `PaneSide` and `PaneState` (independent `cwd`, entries, selection index, scroll offset, `load_gen`, `PaneLoadState`, cursor movement for `↑`/`↓`/`Home`/`End`/`PageUp`/`PageDown`, parent-navigation child reselection, and scroll-to-selection calculation); verify with unit tests in `src/pane.rs` via `cargo test pane::`.
- [x] 3.2 Implement `AppState` managing left/right `PaneState`, active `PaneSide`, `Tab` switching, single-click selection, double-click/Return directory entry or `Tx::open_path` native launch, `Backspace`/`⌘↑` parent navigation, and generation-fenced background directory loading via `rune::task::spawn` + `AppHandle::update_if`; verify stale-load cancellation and navigation state transitions with unit tests via `cargo test app::`.

## 4. Dark Dual-Pane UI Shell (`src/theme.rs`, `src/ui.rs`)

- [x] 4.1 Define dark UI palette, typography, and spacing constants in `src/theme.rs` calibrated to `design/mock.jpg` and build the top navigation/path bar and bottom status/shortcut bar in `src/ui.rs`; verify layout presence and status updates via Rune headless `Runtime` tests (`cargo test ui::`).
- [x] 4.2 Implement the equal-width dual-pane split view with per-pane path header, `Name`/`Size`/`Date Modified` column headers, `El::virtual_rows_key_with` virtualized entry list, distinct active (blue + leading dot) vs inactive selection styling, and inline error/empty states; verify click selection, `Tab` focus switching, and row rendering with Rune headless `Runtime` tests (`cargo test ui::`).
- [x] 4.3 Wire deterministic headless scenes (`default`, `right-active`, `error`) in `src/main.rs` and hook up `App::on_ready` asynchronous startup loading for both panes; verify `cargo run -- --list-scenes` lists all scenes and `cargo run -- --tree target/tree.json --scene default` outputs the expected dual-pane hierarchy.

## 5. Integration & Visual Verification

- [x] 5.1 Render headless snapshots (`--snap target/snap-default.png --scene default --size 1200x760 --scale 2` and `--scene right-active`) and inspect the rendered PNGs against `design/mock.jpg` to verify visual alignment, dark chrome, typography, selection contrast, and spacing.
- [x] 5.2 Run full quality gates (`cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`) and confirm `codegraph sync` indexes the new Rust source modules cleanly.
