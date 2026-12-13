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

### Change 3: `cross-pane-file-operations` *(Completed & Archived)*
**Goal**: Safe, responsive file copy, move, and Trash deletion between panes.
- Cross-pane copy (`F5`), cross-pane move (`F6`), and move-to-Trash (`F8` / `⌘⌫` using the `trash` crate with `DeleteMethod::NsFileManager` so deletions go safely to the macOS Trash).
- Standard macOS clipboard file operations (`⌘C` / `⌘V` copy, `⌥⌘V` move) without conflicting with macOS window shortcuts.
- Background execution on worker threads with inline dark conflict banner (`Keep Both` / `Overwrite` / `Cancel`), click-to-focus on inactive panes, and automatic refresh of affected panes.

### Change 4: `type-ahead-selection` *(Completed & Archived)*
**Goal**: macOS Finder-style keyboard type-ahead filename selection with zero idle timers.
- Typing printable characters in the active pane jumps to the first matching entry (case-insensitive, skipping `..`), refines multi-character prefixes within a lazy 700 ms `Instant` window, cycles on repeated single letters when no doubled prefix matches, scrolls into view, and syncs an open Quick Look preview.

### Change 5: `pane-refresh-and-path-jump` *(Completed & Archived)*
**Goal**: Fast manual pane refresh and keyboard-driven direct directory path navigation.
- Manual refresh: `⌘R` refreshes the active pane in place; `⇧⌘R` refreshes both panes simultaneously, preserving cursor proximity, scroll, and Quick Look synchronization.
- Go to Folder (direct path input): `⇧⌘G` (and `⌘L`) focuses an inline path input field in the top bar prefilled with the active pane's path; supports absolute paths (`/Users/...`), tilde expansion (`~/...`), and relative paths; `Return` navigates (selecting the file if a file path is entered) and `Esc` cancels cleanly.

### Change 6: `inline-file-rename` *(Completed & Archived)*
**Goal**: Safe inline renaming of files and folders directly in the active pane.
- `F2` starts inline rename on the selected entry (excluding `..`), pre-selecting the base name before the file extension (matching Finder).
- `Return` commits the rename off the UI thread with validation (rejecting empty names, `/`, and collisions) and refreshes matching panes and Quick Look; `Esc` cancels.

### Change 7: `app-branding-and-about` *(Completed & Archived)*
**Goal**: Native macOS application identity with icon, version metadata, and About panel.
- Application icon assets (PNG for `rune::set_app_icon` at runtime + `.icns` source for `.app` bundling).
- Version sourced from `Cargo.toml` (`CARGO_PKG_VERSION`) displayed in the native macOS About panel via Rune's `MenuItem::about` + `AboutPanel` along with copyright and license summary.

### Change 8: `oss-release-and-ci` *(Completed & Archived)*
**Goal**: Public open-source repository readiness and automated macOS `.dmg` release pipeline.
- Dual OSS license (`MIT OR Apache-2.0`) with `LICENSE-MIT`, `LICENSE-APACHE`, `Cargo.toml` package metadata, and a public-facing `README.md` (overview, shortcuts, screenshots, build/install notes).
- Reproducible macOS `.app` bundle + `.dmg` packaging script (`Info.plist` version injection, `AppIcon.icns`).
- GitHub Actions workflows: CI (`fmt`, `clippy`, `test` on macOS) and tag-triggered (`v*`) automated `.dmg` release build uploaded to GitHub Releases.

### Future Enhancements (Change 9+)
Deferred until OSS v0.1.0 release is complete:
- New folder creation (`⇧⌘N`), column sorting toggles (`Name`, `Size`, `Date Modified`), directory history (`←` / `→`), and quick filter/search (`⌘F`).
- Multi-selection (`Shift+↑/↓`, `⌘+Click`).
- FSEvents live directory watching for near-zero-CPU automatic refresh.
- Extended Quick Look previews (PDF, audio/video, macOS QuickLook thumbnail integration).
