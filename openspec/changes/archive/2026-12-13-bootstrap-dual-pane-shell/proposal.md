# Proposal

## Why

**zeropane** needs a runnable, lightweight macOS native foundation before layering Quick Look previews and cross-pane file operations. Bootstrapping the Rust + Rune application shell and dual-pane directory browser first establishes the visual architecture (`design/mock.jpg`), low-resource rendering model, and macOS-native keyboard/launching behavior as a solid, verifiable baseline.

## What Changes

- Initialize the Rust binary crate for `zeropane` pinned to the latest Rune `dev` revision (`cfb58d28f7ac4e3633835bc3104ff0ae0c290b81`) with mirrored `[patch.crates-io]` entries and lightweight release/runtime defaults.
- Build a clean dark-themed macOS window shell aligned with `design/mock.jpg`, featuring a native macOS titlebar integration, top path/navigation header bar, evenly split left/right panes, and a bottom status and keyboard-shortcut hint bar.
- Implement two independent directory panes, each maintaining its own current directory path, entry list, cursor selection, and scroll state, with `Tab` switching the active pane.
- Implement non-blocking background directory loading (`..` parent row, directories-first sorted entries with Name, Size, and Date Modified metadata) rendered via virtualized rows (`El::virtual_rows`) for low memory and CPU overhead even in large folders.
- Support keyboard-first and pointer navigation (`↑`/`↓`, `Home`/`End`, `PageUp`/`PageDown`, click selection, `Enter` / double-click to enter directories or launch files and `.app` bundles natively on macOS, `Backspace` / `⌘↑` to navigate to the parent directory) while preserving standard macOS shortcuts (`⌘Q`, `⌘M`, `⌘W`, `⌘H`).
- Add deterministic headless scenes and automated tests using Rune's headless `Runtime` and `--snap` / `--tree` verification.

## Capabilities

### New Capabilities
- `dual-pane-workspace`: Dual-pane macOS dark UI shell, active pane focus switching (`Tab`), top path bar, and bottom status/shortcut bar aligned with `design/mock.jpg`.
- `directory-browsing`: Asynchronous directory enumeration, virtualized entry listing (`Name`, `Size`, `Date Modified`, `..`), independent per-pane cursor/scroll navigation, and native macOS file/app launching.

### Modified Capabilities

## Impact

- Creates `Cargo.toml`, `Cargo.lock`, and initial Rust source modules under `src/` (`main.rs`, `app.rs`, `fs.rs`, `pane.rs`, `theme.rs`, `ui.rs`).
- Adds pinned Git dependency on `anomalyco/rune` (with `[patch.crates-io]` for `winit`, `sctk-adwaita`, `parley_engine`, `wgpu-hal`, `naga`) and minimal standard-library-first Rust code with zero extra heavy dependencies.
- Establishes Rune headless test coverage and snapshot verification workflow for subsequent changes (`quick-look-preview`, `cross-pane-file-operations`).
