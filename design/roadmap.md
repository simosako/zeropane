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

## Completed Changes (v0.1.0)

### Change 1: `bootstrap-dual-pane-shell` *(Completed & Archived)*
**Goal**: Runnable macOS Rust + Rune application matching the clean dark UI in `design/mock.jpg`, with two independent directory-browsing panes.
- Cargo workspace/package setup with pinned Rune Git rev and `[patch.crates-io]` mirror, plus lightweight build/runtime defaults.
- Clean dark UI shell: macOS native window chrome, top navigation/path bar, dual-pane split layout, and bottom status/shortcut bar.
- Independent left & right panes: current directory header, `Name` / `Size` / `Date Modified` columns, parent entry (`..`), keyboard selection (`↑`/`↓`, `Home`/`End`, `PageUp`/`PageDown`), click selection, `Enter` (enter directory or open file / `.app` bundle natively via `Tx::open_path`), `Backspace` / `⌘↑` (go to parent), and `Tab` (switch active pane).
- Non-blocking background directory loading with `El::virtual_rows`.
- Headless verification via Rune (`--snap`, `--tree`, `Runtime` tests).

### Change 2: `quick-look-preview` *(Completed & Archived)*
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

## Completed Changes (v0.2.0)

Prioritized as **A (Change 9) → B (Change 10) → Context Menu (Change 11) → C (Changes 12–13) → D (Change 14)**:

#### Change 9: `folder-creation-visibility-and-sorting` *(Priority 1 — Group A — Completed & Archived)*
**Goal**: Complete everyday core browsing and file-management essentials so users rarely need to fall back to Finder.
- **New folder creation (`⇧⌘N` / `F7`)**: Create a new directory inside the active pane via an inline input flow with validation (rejecting empty names, `/`, and collisions), off-UI-thread creation, pane refresh, and automatic selection of the newly created folder.
- **Hidden files toggle (`⇧⌘.`)**: Default to showing dotfiles and allow toggling visibility of dotfiles/hidden entries (while always keeping `..` when not at `/`) with a subtle clickable top-bar indicator when hidden and a macOS menu action.
- **Per-pane column sorting**: Interactive `Name`, `Size`, and `Date Modified` column headers (plus `⌃⌘1` / `⌃⌘2` / `⌃⌘3` keyboard shortcuts) supporting ascending/descending order independently per pane (keeping folders grouped first and `..` pinned at the top), with live sort direction indicators.

#### Change 10: `multi-selection-and-batch-ops` *(Priority 2 — Group B — Completed & Archived)*
**Goal**: Unlock multi-file selection and safe batch operations across panes.
- **Multi-selection model (per pane)**: Extend pane state to track an anchor and selected item set (excluding `..`) via `⇧↑`/`⇧↓` (range extend), `⌘+Click` (toggle individual), `⇧+Click` (range click), `⌘A` (select all), and `Esc` (clear selection). Single-item navigation resets to standard cursor selection.
- **Selection feedback**: Distinct row highlight for all selected items plus status bar summary (e.g., item count and total size).
- **Batch file operations**: Extend cross-pane copy (`F5`), cross-pane move (`F6`), Move to Trash (`F8` / `⌘⌫`), and clipboard operations (`⌘C` / `⌘V` / `⌥⌘V`) to handle multiple selected items asynchronously with batch conflict handling (`Keep Both` / `Overwrite` / `Skip` / `Cancel`, plus optional apply-to-remaining) and consolidated error reporting.

#### Change 11: `context-menu-mouse-actions` *(Priority 2.5 — Mouse Ergonomics — Completed & Archived)*
**Goal**: Native macOS right-click context menus covering single-item, multi-selection, and empty-area actions.
- **Native macOS context menu via Rune `El::on_secondary_press` + `Tx::popup_menu` (`NSMenu`)**: Zero extra dependencies and headless-testable via Rune's `secondary_down`/`secondary_up`, `popup_menu()`, and `resolve_popup(...)` runtime hooks.
- **Context-aware actions**:
  - Single entry right-click: Open, Quick Look, Rename, Copy/Move to Opposite Pane, Copy (`⌘C`), Move to Trash.
  - Multi-selection right-click: Preserves current multi-selection when right-clicking a selected item and offers batch actions (`Copy N Items to Opposite Pane`, `Move N Items to Opposite Pane`, `Copy N Items`, `Move N Items to Trash`).
  - Pane background / empty-area right-click: New Folder, Paste / Move Items Here (when clipboard has files), Refresh, Toggle Hidden Files, Sort By.

#### Change 12: `history-and-quick-filter` *(Priority 3 — Group C, Part 1 — Completed & Archived)*
**Goal**: Fast in-memory directory navigation and real-time filtering without adding persistent UI chrome.
- **Per-pane directory history (`⌘[` / `⌘]`)**: Maintain bounded back/forward navigation stacks per pane (plus clickable back/forward indicators) preserving cursor proximity when revisiting directories.
- **Inline quick filter (`⌘F`)**: Lightweight, in-memory case-insensitive substring filter for the active pane's current directory; updates visible rows immediately, supports file actions and Quick Look while filtered, and clears cleanly on `Esc` or directory change.

#### Change 13: `bookmarks-popover-and-state-persistence` *(Priority 3 — Group C, Part 2 — Completed & Archived)*
**Goal**: Instant keyboard-first folder bookmarks via a lightweight popover and session state restoration across launches.
- **Popover-style bookmarks (`⌘B` / top-bar trigger)**: Keep the dual-pane UI free of permanent sidebars by presenting an on-demand dark popover overlay with two sections:
  - **Quick Access** (built-in macOS locations: Home, Desktop, Documents, Downloads, Applications, `/Volumes`).
  - **Bookmarks** (user-saved folders, toggled via `⌘D` for the active pane and removable inside the popover).
  - Full keyboard control (`↑`/`↓` + `Return`, quick digit jump `1`–`9`, `Esc` to close) plus macOS Finder-standard jump shortcuts (`⇧⌘H`, `⇧⌘D`, `⇧⌘O`, `⌥⌘L`, `⇧⌘A`).
- **Lightweight state persistence**: Store bookmarks and lightweight preferences/session state (last left/right directories, hidden-files setting, per-pane sort mode, window dimensions) in a small atomic file under `~/Library/Application Support/zeropane/` with graceful fallback when saved paths no longer exist.

#### Change 14: `fsevents-live-directory-watch` *(Priority 4 — Group D — Completed & Archived)*
**Goal**: Near-zero-CPU automatic pane refresh using macOS native filesystem events.
- **macOS FSEvents directory watching**: Watch only the two currently open pane directories (non-recursive, event-driven, no polling loops) with short coalescing/debounce so idle CPU remains near zero.
- **Safe automatic refresh**: Automatically refresh affected panes (and open Quick Look previews) when external apps create, modify, rename, or remove files, while suppressing disruptive refreshes during active inline rename or path-jump input.
- **Manual fallback**: Keep `⌘R` / `⇧⌘R` manual refresh available at all times.

---

### Future Backlog (Post-v0.2.0)
- Extended Quick Look previews (PDF, audio/video, macOS `QLThumbnailGenerator` integration).
- Large operation progress indicator & cancellation + APFS fast clone optimization.
- Undo (`⌘Z`) for recent move/rename operations.
- External app integration (`⌥⌘C` copy path, Open in Terminal, Reveal in Finder) and `.zip` compress/extract via `ditto`.
- On-demand directory size calculation.
