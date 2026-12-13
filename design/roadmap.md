# zeropane Development Roadmap

This document records the agreed OpenSpec change breakdown and core technical decisions for **zeropane**, a lightweight native macOS dual-pane file manager written in Rust with [Rune](https://github.com/anomalyco/rune).

Visual reference: [`design/mock.jpg`](mock.jpg)

---

## Core Technical Decisions

- **Target OS**: macOS only (Apple Metal via Rune, native macOS window chrome, LaunchServices / `Tx::open_path`, macOS Trash).
- **Rune Dependency Strategy**: Pin `rune` and all required `[patch.crates-io]` entries (`winit`, `sctk-adwaita`, `parley_engine`, `wgpu-hal`, `naga`) to an immutable commit revision (`rev`) from the `dev` branch (`cfb58d28f7ac4e3633835bc3104ff0ae0c290b81` as baseline, synced against `../rune`).
- **Keyboard Shortcuts**: Follow **macOS standard conventions** — do not hijack system-standard shortcuts such as `⌘M` (Minimize Window) or `⌘Q` (Quit).
  - Active pane switch: `Tab`
  - Opposite-pane Quick Look toggle: `Space`
  - Cross-pane operations (Change 3): `F5` (Copy to opposite pane), `F6` (Move to opposite pane), `F8` / `⌘⌫` (Move to macOS Trash), plus standard macOS clipboard workflow (`⌘C` / `⌘V` / `⌥⌘V`).
- **Lightweight First**:
  - Use `El::virtual_rows` for directory lists so large folders remain fast and low-memory.
  - Perform filesystem reads, preview loading, and file operations off the UI thread (`rune::Latest<T>`, `rune::task::spawn`).
  - Keep idle CPU/GPU usage near zero (event-driven commits only, `GpuMemoryPolicy`, `rune::prewarm_gpu()`).
- **Quick Look Initial Scope (Change 2)**:
  - Keep initial preview minimal and fast: **text/code (with syntax highlighting)** and **images** only.
  - All other file types (and directories) display concise **metadata** (size, kind, modified date, permissions/item count).
  - Richer formats (e.g., PDF, video, macOS QuickLook thumbnails) are deferred to a later change after core functionality is complete.

---

## Planned OpenSpec Changes

### Change 1: `bootstrap-dual-pane-shell`
**Goal**: Runnable macOS Rust + Rune application matching the clean dark UI in `design/mock.jpg`, with two independent directory-browsing panes.
- Cargo workspace/package setup with pinned Rune Git rev and `[patch.crates-io]` mirror, plus lightweight build/runtime defaults.
- Clean dark UI shell: macOS native window chrome, top navigation/path bar, dual-pane split layout, and bottom status/shortcut bar.
- Independent left & right panes: current directory header, `Name` / `Size` / `Date Modified` columns, parent entry (`..`), keyboard selection (`↑`/`↓`, `Home`/`End`, `PageUp`/`PageDown`), click selection, `Enter` (enter directory or open file / `.app` bundle natively via `Tx::open_path`), `Backspace` / `⌘↑` (go to parent), and `Tab` (switch active pane).
- Non-blocking background directory loading with `El::virtual_rows`.
- Headless verification via Rune (`--snap`, `--tree`, `Runtime` tests).

### Change 2: `quick-look-preview`
**Goal**: Opposite-pane Quick Look preview toggled by `Space`.
- Pressing `Space` on a selected entry in the active pane switches the opposite pane into Quick Look preview mode (left → right or right → left); pressing `Space` again restores the opposite pane's original directory listing and scroll/selection state.
- Moving the selection cursor in the active pane while preview mode is active updates the preview asynchronously via `rune::Latest<T>` (latest-wins, debounced, non-blocking).
- Preview header showing file icon, `Quick Look: <filename>`, size + file kind, and `[Space] Close Preview` button/badge.
- Initial content renderers (bounded for low memory):
  - **Text / source code** (with syntax highlighting and size cap / truncation notice).
  - **Images** (scaled decode via Rune's image support).
  - **Fallback metadata view** for directories, binaries, and unsupported file types.

### Change 3: `cross-pane-file-operations`
**Goal**: Safe, responsive file copy, move, and Trash deletion between panes.
- Cross-pane copy (`F5`), cross-pane move (`F6`), and move-to-Trash (`F8` / `⌘⌫` using the `trash` crate so deletions go safely to the macOS Trash).
- Standard macOS clipboard file operations (`⌘C` / `⌘V` copy, `⌥⌘V` move) without conflicting with macOS window shortcuts.
- Background execution on worker threads with conflict handling (overwrite/skip/cancel or safe non-destructive policy), error surfacing in the status bar, and automatic refresh of affected panes.

### Change 4+: Post-MVP Enhancements
Deferred until Changes 1–3 are solid and verified:
- Inline file/folder rename (`Enter` / `F2` / macOS convention) and new folder creation (`⇧⌘N`).
- Column sorting toggles (`Name`, `Size`, `Date Modified`), directory history (`←` / `→`), and quick filter/search (`⌘F`).
- Multi-selection (`Shift+↑/↓`, `⌘+Click`).
- FSEvents live directory watching for near-zero-CPU automatic refresh.
- Extended Quick Look previews (PDF, audio/video, macOS QuickLook thumbnail integration) and `.app` packaging.
