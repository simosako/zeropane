# Design

## Context

`zeropane` is currently an empty repository initialized with OpenSpec, CodeGraph, and project-local Rust guidelines. See [`proposal.md`](proposal.md) for motivation and [`specs/`](specs/) for required observable behaviors.

Constraints shaping this architecture:
- **macOS only** (Apple Silicon / Intel macOS running on Rune's default native Metal backend).
- **Lightweight first**: minimal dependency tree (standard library + `rune` only in Change 1), off-thread filesystem I/O, virtualized row rendering, and zero idle work.
- **Visual alignment**: dark UI matching [`design/mock.jpg`](../../../design/mock.jpg) — macOS titlebar integration, top path/navigation bar, equal-width left/right file panes with `Name` / `Size` / `Date Modified` columns, vibrant blue active selection row with leading indicator dot, and bottom status bar with shortcut hints.
- **macOS standard shortcuts**: preserve `⌘Q`, `⌘W`, `⌘M`, `⌘H` via native macOS menu bar items (`App::menu_item`) rather than intercepting them for file operations.
- **Rune pin**: pin `anomalyco/rune` and its required `[patch.crates-io]` overrides (`winit`, `sctk-adwaita`, `parley_engine`, `wgpu-hal`, `naga`) to immutable `dev` commit `cfb58d28f7ac4e3633835bc3104ff0ae0c290b81` (matching `../rune`).

## Goals / Non-Goals

**Goals:**
- Deliver a clean, modular Rust crate structure ready to accept Change 2 (`quick-look-preview`) and Change 3 (`cross-pane-file-operations`) without restructuring.
- Render large directories smoothly using `El::virtual_rows_key_with` (zero per-row key heap allocation) and bounded scroll viewports.
- Load directories asynchronously off the UI thread with generation-token cancellation so fast navigation never blocks rendering or applies stale results.
- Support deterministic headless testing (`rune::Runtime` unit/integration tests plus `--snap` / `--tree` scenes) with no live filesystem dependency in UI snapshot tests.

**Non-Goals:**
- Quick Look preview rendering (`Space`) — deferred to Change 2 (`quick-look-preview`).
- Cross-pane copy, move, and Trash deletion (`F5`, `F6`, `F8` / `⌘⌫`) — deferred to Change 3 (`cross-pane-file-operations`).
- Inline rename, column sort toggling, history back/forward navigation, search filter, multi-selection, and FSEvents live watching — deferred to Change 4+.
- Cross-platform abstractions for Windows or Linux.

## Decisions

### 1. Crate & Dependency Configuration
- **Decision**: Single binary crate (`zeropane`, Rust `edition = "2024"`) depending only on `rune` (pinned to `rev = "cfb58d28f7ac4e3633835bc3104ff0ae0c290b81"`) plus mirrored `[patch.crates-io]` entries (`winit`, `sctk-adwaita`, `parley_engine`, `wgpu-hal`, `naga`). Keep `#![forbid(unsafe_code)]` at crate root.
- **Rationale**: Zero extra dependencies in Change 1 keeps compile times, binary size, and memory footprint minimal. `std::fs` handles directory enumeration and metadata, and Rune's built-in `Tx::open_path` handles native macOS file and `.app` bundle launching without manual Objective-C FFI.
- **Alternatives considered**:
  - Using `../rune` path dependency: faster offline iteration, rejected in favor of pinned Git `rev` for clean OSS reproducibility (per user decision).
  - Adding `chrono` / `jiff` for relative timestamps: rejected in Change 1; simple `SystemTime` elapsed formatting (`just now`, `2m ago`, `3h ago`, `4d ago`, or `YYYY-MM-DD` via a small pure-Rust civil-date helper) avoids pulling extra crates.

### 2. Module Layout
```text
src/
├── main.rs    # prewarm_gpu(), App::new(), macOS MenuItem setup, scenes, CLI entrypoint
├── app.rs     # AppState (left/right PaneState, active PaneSide, AppHandle, key dispatch)
├── pane.rs    # PaneState, PaneSide, selection/scroll math, virtual row model
├── fs.rs      # DirEntry, EntryKind, async directory reader, sorting, formatting, .app detection
├── theme.rs   # Dark palette & typography constants matched to design/mock.jpg
└── ui.rs      # Top bar, dual-pane split view, virtualized row list, bottom status bar
```
- **Rationale**: Clean separation between pure domain/filesystem logic (`fs.rs`, `pane.rs`), application orchestration (`app.rs`), visual tokens (`theme.rs`), and Rune view functions (`ui.rs`) keeps unit tests fast and makes Change 2 (swapping the opposite pane's body to a preview view) straightforward.

### 3. Asynchronous Directory Loading with Generation Fencing
- **Decision**: Each `PaneState` holds a monotonically increasing `load_gen: u64` and `status: PaneLoadState` (`Loading`, `Ready`, `Error(String)`). Navigating a pane increments `load_gen`, clears/marks pending state, and spawns a one-off background job via `rune::task::spawn`. When the worker finishes `std::fs::read_dir`, it pushes the result back via `AppHandle::update_if`, which drops the result if `pane.load_gen != gen`.
- **Rationale**: Guarantees the UI thread never blocks on disk I/O (including slow network mounts or large folders) and prevents stale directory listings from overwriting a newer navigation target. Uses zero background threads when idle.
- **Alternatives considered**:
  - `rune::Latest<T>` per pane: good for debounced preview queries (Change 2), whereas explicit per-pane generation tokens on `rune::task::spawn` give immediate, non-debounced navigation response and clean `select_child_after_load` support when ascending to a parent directory (`..` / `Backspace` / `⌘↑`).

### 4. macOS Native Semantics & `.app` Bundle Handling
- **Decision**:
  - Detect macOS application bundles by checking `entry.is_dir && name.ends_with(".app")` (case-insensitive) and classify them as `EntryKind::AppBundle`.
  - Pressing `Return` or double-clicking a regular directory navigates into it; pressing `Return` or double-clicking a regular file or `EntryKind::AppBundle` invokes `tx.open_path(&entry.path)`.
  - Configure native macOS menu items (`MenuItem::about`, standard Edit/Window/App shortcuts like `⌘Q`, `⌘W`, `⌘M`, `⌘H`) via `App::menu_item` so macOS handles window minimization/quit natively before app key handlers run.
  - Handle pane navigation keys (`Tab`, `ArrowUp`, `ArrowDown`, `Home`, `End`, `PageUp`, `PageDown`, `Return`, `Backspace`, `⌘ArrowUp`) in `App::on_key` (or window key layer) without intercepting `⌘M`, `⌘Q`, `⌘W`, or `⌘H`.
- **Rationale**: Matches user expectations for a native macOS Finder replacement while preserving Midnight Commander-style dual-pane speed.

### 5. Virtualized List & Viewport Scroll Tracking
- **Decision**: Render each pane's file list inside a bounded `.grow(1.0).min_h(0.0).scroll(...)` container using `El::virtual_rows_key_with` with fixed row height (`28.0 pt`). Track the visible viewport height / scroll offset (`El::on_scroll_offset` / fixed row height calculation) and call `tx.scroll_to_y` when keyboard navigation moves the cursor outside the visible window.
- **Rationale**: Fixed-height virtualized rows ensure O(visible rows) layout and paint time even in directories with tens of thousands of entries, keeping memory and CPU usage minimal.
- **Design hook for Change 2**: Each pane's right/left slot renders through a pane body renderer (`pane_view`) so Change 2 can swap the inactive pane body to a Quick Look preview without disturbing the shell chrome or the pane's retained directory state.

### 6. Dark Visual Palette (`design/mock.jpg`) & Headless Verification
- **Decision**: Define explicit dark-theme colors in `theme.rs` calibrated to `design/mock.jpg` (`ColorScheme::Dark` forced on `App` for macOS native dark titlebar/traffic lights):
  - Window/pane canvas: `#1E1F22`, top/bottom chrome & inactive surfaces: `#26282C` / `#202226`, subtle hairline dividers: `#32353B`.
  - Active selection fill: macOS blue (`#0A66E6` / `#1472F5`) with a crisp leading dot indicator; inactive pane selection uses a muted dark surface (`#2D3139`) so active focus is immediately obvious.
  - Primary text `#E6E8EC`, secondary metadata `#8E95A2`, folder icon tint `#4BA3FF`, file icon tint `#9AA2B1`.
- **Headless scenes**: Register deterministic scenes on `AppSpec::scenes` (e.g., `"default"`, `"right-active"`, `"error"`) populated with deterministic in-memory sample entries so `--snap` and `--tree` produce stable, reproducible visual regression snapshots in CI and agent verification.

## Risks / Trade-offs

- **[Risk] Rust toolchain version mismatch with Rune** (`../rune/rust-toolchain.toml` specifies `1.99.1`, whereas local environment currently has `1.97.1`) → **Mitigation**: Verify compilation immediately in Task 1; if Rune requires a newer stable Rust compiler, upgrade via `rustup update stable` and record the minimum Rust version.
- **[Risk] Symlinks or permission-denied entries inside large directories** → **Mitigation**: Use `entry.metadata()` with fallback to `fs::symlink_metadata()` on error so broken symlinks still render gracefully without failing the entire directory listing; surface directory-level `read_dir` errors as an inline pane error state with parent navigation intact.
- **[Risk] Bottom bar shortcut hints diverging from future changes** → **Mitigation**: Display the planned macOS-consistent shortcut hints cleanly (e.g., `[Tab] Switch Pane`, `[Return] Open`, `[⌘↑ / ⌫] Parent` in Change 1, expanding cleanly as Quick Look and File Operations land in Changes 2–3) rather than advertising unimplemented keybindings that fail silently.
- **[Risk] Double-click detection on virtualized rows** → **Mitigation**: Use Rune's pointer click-count or track `(last_clicked_pane, last_clicked_index, Instant)` within a macOS-standard double-click threshold (`400ms`) so both single-click selection and double-click open work reliably in desktop and headless tests.
