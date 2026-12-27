# zeropane Development Roadmap

This document records the agreed OpenSpec change breakdown and core technical decisions for **zeropane**, a lightweight native macOS dual-pane file manager written in Rust with [Rune](https://github.com/anomalyco/rune).

Visual reference: [`design/mock.jpg`](mock.jpg)

---

## Core Technical Decisions

- **Target OS**: macOS only (Apple Metal via Rune, native macOS window chrome, LaunchServices / `Tx::open_path`, macOS Trash, native Dock menu, and AppKit drag-and-drop).
- **Rune Dependency Strategy**: Pin `rune`, `rune-deflate`, `rune-highlights`, and `rune-kit-core` (`markdown`, `syntax`, `mermaid`, `ansi-log`) to an immutable commit revision (`rev`). Active fork patches, upstream issue links, and the upstream sync/retirement checklist are tracked in [`design/rune-patches.md`](rune-patches.md).
- **Keyboard Shortcuts**: Follow **macOS standard conventions** — do not hijack system-standard shortcuts such as `⌘M` (Minimize Window), `⌘W` (Close Window), or `⌘Q` (Quit).
  - Active pane switch: `Tab`
  - Opposite-pane Quick Look toggle: `Space` (with `⌥Z` line wrap toggle, `←`/`→` PDF paging & media seek, `⇧Space` media play/pause)
  - Remote SSH/SFTP connection: `⌘K` (Connect to Server popover) and `ssh://` inline path navigation
  - Cross-pane operations: `F5` (Copy to opposite pane), `F6` (Move to opposite pane), `F8` / `⌘⌫` (Move to macOS Trash locally; confirmed permanent delete on SSH remotes), standard macOS clipboard workflow (`⌘C` / `⌘V` / `⌥⌘V`), plus native in-app and external macOS drag-and-drop.
  - Dual-pane layout & creation: `⌘U` (Swap Panes in place with zero I/O), `⇧⌘U` (Match Opposite Pane to active location), `F4` (Open in configured Editor), and `⌥⌘N` / `⇧F4` (New File).
- **Lightweight First**:
  - Enforce `#![deny(unsafe_code)]` across the crate (confining required macOS FFI such as Darwin `clonefile(2)` / `renamex_np(2)` syscalls and `QLThumbnailGenerator` to small, well-tested FFI boundary modules) and keep dependencies minimal.
  - Use `El::virtual_rows` for directory lists and large previews so large folders and files remain fast and low-memory.
  - Perform filesystem reads, preview loading, and file operations off the UI thread (`rune::Latest<T>`, `rune::task::spawn`).
  - Keep idle CPU/GPU usage near zero (event-driven commits only, `GpuMemoryPolicy`, `rune::prewarm_gpu()`, and window-closed Dock standby via `App::keep_running` + `App::release_gpu_when_closed`).
- **Quick Look Scope**:
  - Bounded, off-UI-thread opposite-pane previews for **local files** covering: **text/code** (with syntax highlighting and toggleable line wrapping), **images & `.icns`**, **rich Markdown** (with `Source`/`Rendered` toggle, GFM tables, bounded local images, and embedded Mermaid), **standalone Mermaid diagrams**, **Diff/Patch** (`Split`/`Unified`), **ANSI-colored logs**, **read-only `.zip` archive listings**, **on-demand PDF page rasterization**, **native AVFoundation video (poster-first) & audio (paused-by-default) playback**, and **progressive macOS `QLThumbnailGenerator` content thumbnails** for eligible unsupported regular files (Office, iWork, HEIF/AVIF/TIFF/PSD/RAW, fonts, 3D models, third-party Quick Look extensions).
  - Bounded, debounced (`150 ms`) on-demand previews for **remote SSH/SFTP files** via cancellable SFTP prefix reads covering **text/code/Markdown/Mermaid/Diff/ANSI logs** (`<= 256 KiB`, zero remote Markdown image fetches) and **in-memory images** (`<= 4 MiB`, zero local disk temp files), falling back to zero-download metadata for oversized/media/PDF/ZIP/other remote files.
  - Bounded, debounced (`35 ms`) on-demand previews for **virtual `.zip` archive entries** via cancellable streaming `Store`/`Deflate` decompression covering **text/code/Markdown/Mermaid/Diff/ANSI logs** (`<= 256 KiB`, zero local/nested Markdown image fetches) and **in-memory images** (`<= 4 MiB`, zero temp disk files), falling back to zero-decompression archive metadata for directories, symlinks, encrypted/unsupported/oversized/media/PDF/nested-ZIP entries.
  - Directories, `.app` bundles, skip-listed binary/system files, and native-preview error fallbacks display concise **metadata** (size, kind, modified date, permissions/item count).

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

## Completed Changes (v0.2.1 – v0.2.5)

*(Note: `v0.2.1` shipped a maintenance fix avoiding a UTF-8 boundary panic in `is_app_bundle_name`.)*

### Change 15: `homebrew-cask-distribution` *(v0.2.2 — Completed & Archived)*
**Goal**: Zero-friction macOS installation and upgrades via a dedicated Homebrew custom tap Cask.
- Published `Casks/zeropane.rb` in `simosako/homebrew-tap` with automated `com.apple.quarantine` clearing in `postflight_steps` for ad-hoc signed builds.
- Added deterministic Cask rendering (`scripts/render-homebrew-cask.sh`) and an automated `update-homebrew-tap` job in `.github/workflows/release.yml` on `v*` tag pushes.
- Updated `README.md` with `brew install --cask simosako/tap/zeropane` as the recommended installation method alongside manual `.dmg` instructions.

### Change 16: `dock-bookmarks-menu` *(v0.2.3 — Completed & Archived)*
**Goal**: Native macOS Dock right-click bookmarks menu with low-resource window-closed standby.
- Populated the macOS Dock icon right-click menu (`MenuItem::dock()`) with Quick Access folders and user bookmarks (disambiguating duplicate names), dynamically synced on bookmark changes and opening selected folders directly into the left pane.
- Enabled macOS-standard window-closed standby (`App::keep_running` + `App::release_gpu_when_closed`), pausing FSEvents watchers and flushing persisted state when closed (`⌘W`) and reopening cleanly via Dock click, Dock bookmark, or `File -> New Window` (`⌘N`).

### Change 17: `preview-text-wrap` *(v0.2.4 — Completed & Archived)*
**Goal**: Readable long prose and code lines in Quick Look text previews without ellipsis truncation.
- Enabled soft line wrapping by default (`preview_wrap = true`) inside virtualized text/code Quick Look rows, with a header `Wrap` button, `⌥Z` shortcut, and `View -> Wrap Preview Lines` menu item.
- Added unwrapped horizontal-scrolling mode (`scroll_xy`) when wrap is toggled off and persisted `preview_wrap` in `state.conf`.

### Change 18: `zip-archive-preview` *(v0.2.5 — Completed & Archived)*
**Goal**: Fast, bounded, read-only `.zip` archive inspection in Quick Look with zero extra dependencies.
- Added a pure-Rust off-UI-thread ZIP Central Directory (including ZIP64) parser enforcing strict entry and byte bounds without decompressing payloads.
- Rendered a virtualized archive listing (`Name`, `Size`, `Packed`) with summary bar (item count, uncompressed size, savings ratio, encryption badge) and graceful metadata fallback for corrupt/unsupported archives.

### Change 19: `markdown-rich-preview` *(v0.2.5 — Completed & Archived)*
**Goal**: Crisp formatted Markdown rendering by default in Quick Look with on-demand raw source inspection.
- Integrated `rune-kit-core` (`markdown`, `syntax`) to render `.md` / `.markdown` files with headings, emphasis, lists, task checkboxes, blockquotes, syntax-highlighted code blocks, GFM tables, clickable external links, and bounded async local image loading (capped at 16 images per document).
- Added a compact `Source` / `Rendered` header toggle (showing `Wrap` / `⌥Z` in raw source mode) and prompt cache/image release on preview close or target switch.

### Change 20: `pdf-and-icns-preview` *(v0.2.5 — Completed & Archived)*
**Goal**: Native macOS PDF document pagination and `.icns` icon previews in Quick Look with zero new dependencies.
- Routed `.icns` files through Rune's bounded `ImageCache` pipeline (`macOS Icon`).
- Added off-UI-thread PDF rasterization via macOS CoreGraphics (`rune::PdfPreview`, <= 64 MiB limit, `max_edge_px = 1920`, single active page in memory) with `Prev` / `Next` controls, `Page N / M` indicator, `←` / `→` page turning, and latest-wins cancellation.

### Change 21: `developer-rich-previews` *(v0.2.5 — Completed & Archived)*
**Goal**: First-class developer previews for Mermaid diagrams, diffs/patches, and ANSI-colored logs.
- Enabled `rune-kit-core` `"mermaid"` and `"ansi-log"` features (workspace-internal only, zero new third-party crates).
- Added native vector Mermaid diagram rendering (embedded ` ```mermaid ` blocks inside Markdown and standalone `.mmd` / `.mermaid` files with `Source` / `Rendered` toggle), virtualized `DiffView` for `.diff` / `.patch` files (`Split` / `Unified` toggle, `+added / -removed` stats, synced `Wrap`), and virtualized `LogView` for `.ansi` / `.ans` and ANSI-escaped `.log` / text files.

### Change 22: `media-playback-preview` *(v0.2.5 — Completed & Archived)*
**Goal**: Native macOS video and audio Quick Look previews with zero idle redraws when paused or settled.
- Added off-thread media probing (`rune::probe_media`) and native AVFoundation/CoreVideo playback for video (`.mp4`, `.mov`, `.m4v` — poster-first, paused on load) and audio (`.mp3`, `.m4a`, `.wav`, `.aac`, `.aif`, `.aiff`, `.flac`, `.caf` — paused on load).
- Provided compact transport controls (Play/Pause + `⇧Space`, `-5s` / `+5s` + `←` / `→`, scrub slider, `MM:SS / MM:SS`, Mute/Unmute), subtitle duration/dimensions, immediate player teardown on close/switch, and metadata fallback for unsupported/corrupt media.
- Also refreshed macOS application icon assets in `v0.2.5`.

---

## Completed Changes (v0.3.0 – v0.3.4)

### Change 23: `unified-titlebar-and-pane-path-edit` *(v0.3.0 — Completed & Archived)*
**Goal**: Reclaim vertical listing space and allow direct per-pane inline path editing.
- Removed the redundant global top navigation bar (`top-bar`) and active-pane badge; moved the `Bookmarks` trigger and conditional `Hidden Off` indicator into the trailing side of the unified macOS titlebar.
- Made both left and right pane header path areas directly clickable to focus an inline path editor in place (matching `⇧⌘G` / `⌘L`), moving contextual `[Return] Go  [Esc] Cancel` hints and path validation errors to the bottom status bar.

### Change 24: `add-in-app-file-drag-and-drop` *(v0.3.1 — Completed & Archived)*
**Goal**: Native mouse drag-and-drop for single and multi-selected files inside zeropane.
- Added in-app drag-and-drop via Rune's `app_drag` and `on_modifiers` APIs supporting single items and active multi-selections across panes, into subfolders, and onto `..` (rejecting `.app` bundles as folder targets, self/descendant drops, same-directory drops, and Quick Look panes).
- Implemented Finder-compliant Move/Copy resolution (same-volume Move, cross-volume Copy, `⌥` forces Copy, `⌘` forces Move) using cached per-pane `dev_id`, with dimmed source rows, floating drag pill with live Copy/Move badge, single-target drop highlights, and shared conflict-aware off-thread transfer execution.

### Change 25: `add-external-file-drag-and-drop` *(v0.3.2 — Completed & Archived)*
**Goal**: Seamless drag-in and drag-out interoperability with Finder, Desktop, and other macOS apps.
- Added external file drop-in (`El::on_drop_files`) accepting files, directories, `.app` bundles, and staged macOS file promises/images into either pane, folder rows, or `..` as off-thread Copy transfers with target-pane activation and inline conflict handling.
- Added seamless external drag-out handoff (`El::drag_out`) transitioning from in-app drag to a native `NSDraggingSession` when leaving the window with symmetric Copy-only semantics, no in-app re-drop after handoff, preserved source dimming across the session, and post-drop cleanup/synchronization.

### Change 26: `per-arch-macos-distribution` *(v0.3.3 — Completed & Archived)*
**Goal**: Halve download and installed bundle size by shipping architecture-specific macOS builds.
- Replaced the tag-release Universal `.dmg` with separate Apple Silicon (`arm64`) and Intel (`x86_64`) `.dmg` artifacts and `.sha256` checksums in `.github/workflows/release.yml`.
- Updated `scripts/render-homebrew-cask.sh` and `simosako/homebrew-tap` to use Homebrew Cask's `arch arm: "arm64", intel: "x86_64"` selector, keeping `brew install` / `brew upgrade` identical on every Mac while retaining local `--arch universal` support in `scripts/package-macos.sh`.

### Change 27: `apfs-clonefile-copy` *(v0.3.4 — Completed & Archived)*
**Goal**: Near-instant, zero-duplication regular-file copying on the same macOS APFS volume.
- Added an isolated zero-dependency macOS FFI boundary (`src/macos_clone.rs`) wrapping Darwin's `clonefile(2)` (`CLONE_NOFOLLOW | CLONE_NOOWNERCOPY`) while keeping `#![deny(unsafe_code)]` across the rest of the crate.
- Integrated per-file APFS Copy-on-Write cloning into `copy_entry_recursive` across all copy workflows (`F5`, `⌘V`, drag-and-drop copy, `Keep Both`, staged `Overwrite`, and files inside copied directories / `.app` bundles), with same-volume `dev()` pre-checking, sticky fallback on non-APFS volumes, per-file `EXDEV` fallback, and strict propagation of hard errors (`EEXIST`, `EACCES`, `ENOSPC`, etc.).

### Change 28: `open-in-terminal` *(v0.3.4 — Completed & Archived)*
**Goal**: Fast, zero-startup-scan "Open in Terminal" workflow from pane/folder context menus, `File` menu, and `⌃⌘T`.
- Added `src/terminal.rs` with a curated macOS terminal catalog (`Terminal`, `iTerm2`, `Ghostty`, `Warp`, `WezTerm`, `kitty`, `Alacritty`, `Rio`, `Hyper`, `Tabby`), custom `.app` support, and off-UI-thread `/usr/bin/open` launching (applying `--working-directory` for `Alacritty`, zero AppleScript, explicit missing-app error reporting without silent fallback).
- Added dynamic `Open in <Terminal>` to empty pane background right-click menus (disabled on load errors), single regular directory row right-click menus, and `File -> Open in <Terminal>` (`⌃⌘T`, always targeting the active pane's current directory).
- Added `zeropane -> Terminal App…` with zero startup scanning, on-demand off-thread catalog detection, a lightweight dark picker popover with `Choose Other…` (`NSOpenPanel`), and `terminal_app` persistence in `state.conf`.

---

## Completed Changes (v0.3.5 – v0.3.8)

*(Note: `v0.3.5` shipped code hardening, deduplication, test fixture consolidation, and hot-path allocation/UI-thread I/O optimizations; `v0.3.6` bumped Rune to `fe9b5cfd`, trimmed release binary size by disabling unused Rune features, and fixed canceling inline rename on empty pane clicks.)*

### Change 29: `finder-compatible-external-dnd` *(v0.3.7 — Completed & Archived)*
**Goal**: Full macOS Finder-compatible bidirectional external drag-and-drop with live volume/modifier cursor feedback.
- Upgraded external drag-out (`zeropane → Finder`) to advertise Move, Copy, and Link (`⌥` Copy, `⌘` Move, `⌥⌘` Alias) with native Finder negotiation and non-destructive post-move synchronization.
- Upgraded external drop-in (`Finder → zeropane`) to match Finder's volume and modifier rules (same-volume Move, cross-volume Copy, `⌥` Copy, `⌘` Move, same-parent Move refusal, Copy-only protection for staged promises/screenshots) with off-thread `dev_id` probing and live AppKit `DropFeedback` cursor badges via `simosako/rune`.

### Change 30: `undo-redo-file-operations` *(v0.3.8 — Completed & Archived)*
**Goal**: Safe, bounded in-memory Undo (`⌘Z`) and Redo (`⇧⌘Z`) for recent reversible file operations with native macOS Edit menu validation.
- Recorded up to 50 recent reversible operations (single/batch non-overwrite Moves, Renames including APFS case-only renames, and empty New Folders) in bounded in-memory stacks cleared on quit.
- Executed Undo/Redo asynchronously off the UI thread with strict non-destructive safety guards (refusing collisions, missing parents, and non-empty directories) and retry-aware failure retention.
- Integrated dynamic macOS `Edit -> Undo` / `Edit -> Redo` titles and `validateMenuItem:` enablement via `simosako/rune`, automatically yielding to focused `TextEdit` undo history during inline text editing.

---

## Completed Changes (v0.4.0)

### Change 31: `external-app-integration` *(v0.4.0 — Completed & Archived)*
**Goal**: Native macOS Copy Path (`⌥⌘C`) and Reveal/Open in Finder (`⌥⌘R`) integration complementing `Open in Terminal`.
- Added `src/finder.rs` for plain-text POSIX path formatting, `/usr/bin/open` / `/usr/bin/open -R` argument builders, dangling-symlink-safe existence checks, and off-UI-thread Finder launching with explicit error reporting.
- Added `⌥⌘C` (`Edit -> Copy Path`, `Copy Path`, `Copy N Paths`, `Copy Folder Path`) writing plain text without file URLs and falling back to the active pane's current directory when no real entry is selected.
- Added `⌥⌘R` (`File -> Reveal in Finder`, row/batch `Reveal in Finder`, pane background `Open in Finder`) with a 100-item batch-reveal safety fallback to opening the current folder, error-pane guards, and headless-safe test seams.

### Maintenance: Codebase Modularization & Rune `release_hidden` Fix *(Completed)*
- Split overgrown monolithic modules (`src/app.rs`, `src/ui.rs`, `src/preview.rs`) into cohesive submodules (`src/app/{mod,bookmarks,drag_drop,external,input,navigation,operations,preview}.rs` + `src/app/tests/`, `src/ui/{mod,overlays,pane,preview,tests}.rs`, `src/preview/{mod,classify,zip,media,rich,tests}.rs`) with zero behavioral changes.
- Fixed the macOS `⌘W` (`release_gpu_when_closed`) `enter.rs:292` panic by bumping the pinned `simosako/rune` fork to `cf087c85` (rehydrating `LayoutStore` slots after `release_hidden`, tracked upstream at `anomalyco/rune#11902`) with a headless regression test.

### Change 32: `operation-progress-and-cancellation` *(v0.4.0 — Completed & Archived)*
**Goal**: Live, flicker-free transfer progress reporting and safe cooperative mid-transfer cancellation across all copy and move workflows.
- Added reusable `TransferControl` (`Arc<AtomicBool>`), bounded cancellable pre-scan (`50,000` entries / `400 ms`), and `256 KiB` chunked fallback byte copying while preserving macOS APFS `clonefile(2)` fast cloning and per-file progress accounting.
- Added cooperative cancellation via `Escape` (below conflict banners and modal popovers) or the status bar `Cancel (Esc)` button, with safe partial-artifact cleanup (including read-only nested directories), source preservation on cross-volume move cancel, staged `.zeropane-stage` overwrite protection, and completed-move undo history retention for cancelled batches.
- Added a delayed (`200 ms` one-shot wakeup) compact status-bar progress track and `Cancel (Esc)` control with throttled (`100 ms`) worker updates, static indeterminate fallback (zero continuous GPU animation), and a deterministic `op-progress` devtools scene.

### Change 33: `zip-compress-and-extract` *(v0.4.0 — Completed & Archived)*
**Goal**: Finder-compatible `.zip` compression and smart extraction in the active pane via macOS `/usr/bin/ditto` with live progress and zero new crate dependencies.
- Added `src/archive.rs` wrapping `/usr/bin/ditto -V` off the UI thread with Finder-compatible `--sequesterRsrc` preservation, single-file vs directory/bundle `--keepParent` handling, APFS `clonefile(2)`-backed multi-item staging (`Archive.zip`), Archive Utility-style smart unwrapping, non-destructive sibling auto-renaming (` 2.zip` / ` 2`), and fast Central Directory pre-checks for empty and password-protected archives.
- Streamed real-time byte and file progress from `ditto -V` (using bounded pre-scan totals for Compress and ZIP Central Directory `total_uncompressed` for Extract) into the shared `200 ms` delayed status-bar progress indicator and `Cancel (Esc)` control, killing `ditto` promptly and removing hidden staging trees on cancel.
- Added `Compress "<name>"`, `Compress N Items`, and `Extract` to row context menus and `File -> Compress` / `File -> Extract` to the native macOS menu bar while preserving native `Enter` / double-click `open_path` behavior.

---

## Completed Changes (v0.4.1)

### Change 34: `on-demand-directory-size` *(v0.4.1 — Completed & Archived — Fixes #3)*
**Goal**: Safe, zero-polling, on-demand recursive size calculation for directories and `.app` bundles across Quick Look, pane `Size` columns, and the status bar.
- Added pure-Rust, zero-dependency `src/dir_size.rs` (`#![deny(unsafe_code)]`) with iterative `lstat` traversal, logical (`st_size`) decimal SI totals, dotfiles inclusion, symlink cycle prevention (one-level top-level target resolution), `nlink > 1` hardlink deduplication, same-volume (`st_dev`) boundary protection, unreadable-subdirectory skipping (`~` partial indicator), and single-pass active-pane traversal attributing both total size and all immediate child directory/`.app` subtotals with zero extra passes.
- Added automatic off-UI-thread recursive size calculation in Quick Look (`Space`) for directories and `.app` bundles (excluding `..`, reusing cached pane sizes when available) that propagates completed sizes back into the active pane's `Size` column and cancels immediately on cursor move or preview close.
- Added `View -> Calculate Folder Size` (`⌃⌘S`), empty-pane `Calculate Folder Size`, row `Calculate Size`, and multi-selection `Calculate Sizes` context menus, independent per-pane status-bar `Total:` summaries, delayed (`200 ms`) live progress with clickable `Cancel (Esc)`, `None`-last `Size` sorting with in-place auto-re-sorting, and immediate cooperative cancellation/clearing on navigation, refresh (`⌘R`/`⇧⌘R`), FSEvents updates, and window close (`⌘W`).

### Maintenance: Full Codebase Review & Refactoring *(v0.4.1 — Completed)*
- Hardened core filesystem operations (`src/ops.rs`, `src/macos_clone.rs`, `src/archive.rs`, `src/state_store.rs`, `src/fs.rs`, `src/watcher.rs`): added atomic macOS `renamex_np(RENAME_EXCL)` support for non-overwrite moves/renames and archive staging, hardened rollback cleanup and special-file/FIFO guards, preserved fallback copy mtimes, extracted shared `src/zip_index.rs` for ZIP/ZIP64 Central Directory parsing, and reduced allocations in `src/dir_size.rs` and `src/fs.rs`.
- Hardened app lifecycle and UI (`src/app/`, `src/ui/`, `src/preview/`, `src/scenes.rs`): tore down preview/media/timers cleanly on `⌘W` standby, guarded menu/drag actions during modals and standby, fixed non-Latin `⌘C`/`⌘V` shortcuts and ZIP64 archive summary overflow, switched `Palette` to `&'static Palette`, extracted devtools scenes into `src/scenes.rs`, and eliminated flaky timing waits and leaked preview threads in the test suite.

---

## Completed Changes (v0.4.2)

*(Note: `v0.4.2` also includes a Quick Look line-wrap fix preserving vertical scroll position when enabling line wrap, `#5`.)*

### Change 35: `ql-thumbnail-preview` *(v0.4.2 — Completed & Archived)*
**Goal**: Progressive, cancellable macOS `QLThumbnailGenerator` content-thumbnail previews for unsupported regular files (Office, iWork, HEIF/AVIF/TIFF/PSD/RAW, fonts, 3D models, and third-party Quick Look extensions) while preserving instant metadata rendering, low memory usage, and strict FFI isolation.
- Added minimal-feature typed `objc2` dependencies (`default-features = false`, zero `objc2-app-kit` / `objc2-ui-kit` crates, zero version duplicates) and isolated all Objective-C / CoreGraphics FFI in `src/macos_ql_thumb.rs` (`Thumbnail`-only representation, `iconMode = false`, max 960 pt @ 2x / 1920 px cap, 3 s bounded timeout, cooperative `cancelRequest:`, and sRGB straight-alpha RGBA8 conversion).
- Expanded `src/preview/classify.rs` with descriptive `kind_label` mappings and an explicit skip-list for non-thumbnailable binary/system/archive files (`.DS_Store`, `.o`, `.a`, `.dylib`, `.so`, `.wasm`, `.dmg`, `.pkg`, `.sqlite`, `.tar`/`.gz`/`.7z`/`.rar`, etc.), while strictly excluding directories, `..`, `.app` bundles, and native-preview error fallbacks.
- Wired a generational cancellable `ActivePreviewThumbnailJob` slot into `AppState` and `teardown_preview_resources()` so metadata cards appear instantly, upgrade smoothly to a hybrid framed thumbnail + compact metadata strip when macOS returns a content thumbnail, cancel immediately on cursor move / navigation / refresh / close / `⌘W` standby, and maintain zero idle redraws.
- Added a deterministic `quick-look-thumbnail` devtools scene (`src/scenes.rs`) plus headless UI, lifecycle, classification, and FFI unit tests.

---

## Completed Changes (v0.5.0)

*(Shared SSH/SFTP architecture: thin pure-Rust SFTP v3 client over macOS `/usr/bin/ssh -o BatchMode=yes -s sftp` with zero new dependencies — no `tokio` or crypto crates — reusing the user's pre-configured `~/.ssh/config`, keys, `ssh-agent`, `ProxyJump`, and `known_hosts`, with strict bandwidth caps, zero idle polling, and clean session teardown preserving sessions while shadowed behind opposite-pane Quick Look and closing them once unreferenced, explicitly disconnected, on `⌘W` standby, or on `⌘Q` quit.)*

### Change 36: `ssh-remote-browsing` *(v0.5.0 — Completed & Archived)*
**Goal**: Generic `Location` abstraction and read-only SSH/SFTP remote directory browsing without blocking the UI thread.
- Introduced the generic `Location` abstraction (`Local` / `Ssh`, reusable for future virtual `.zip` browsing) across panes, history, and navigation.
- Added on-demand `~/.ssh/config` host discovery (`src/ssh/config.rs`), the `⌘K` (`Go -> Connect to Server…`) popover, and `ssh://` inline path-bar navigation.
- Added non-blocking read-only remote directory listing (with bounded entry cap and on-demand symlink resolution), zero-download metadata-only initial Quick Look (`Return`/double-click on remote files), `[SSH]` pane header badge with disconnect support, and clean session lifecycle management.

### Maintenance: Off-UI-Thread FSEvents Registration *(v0.5.0 — Completed)*
- Moved macOS FSEvents watcher registration and volume/path probing off the UI thread (`src/watcher.rs`) to eliminate startup and navigation latency on slow or unresponsive paths.

### Change 37: `ssh-remote-file-ops` *(v0.5.0 — Completed & Archived)*
**Goal**: Full SFTP remote file management and bidirectional Local ↔ Remote / Remote ↔ Remote transfers with cooperative cancellation.
- Extended the pure-Rust SFTP v3 client with write primitives, OpenSSH extensions (`posix-rename@openssh.com`, `copy-data` with stream fallback), and bounded in-flight read/write pipelining (`32 KiB × 12`).
- Enabled remote inline rename (`F2`), new folder (`F7` / `⇧⌘N`), confirmed permanent recursive deletion (`F8` / `⌘⌫` via inline dark `[D] Delete Permanently` / `[Esc] Cancel` banner ignoring `Return`), Local ↔ Remote and Remote ↔ Remote copy/move (`F5` / `F6`, staged overwrite safety, partial-artifact cleanup on `Escape` cancel), in-memory remote clipboard (`⌘C` / `⌘V` / `⌥⌘V` with macOS pasteboard precedence), remote in-app drag-and-drop (Finder volume/modifier rules), and remote-aware context menus/status-bar hints while keeping Undo/Redo and local-only macOS actions cleanly scoped.

### Change 38: `ssh-remote-quick-look` *(v0.5.0 — Completed & Archived)*
**Goal**: Bounded on-demand remote Quick Look previews, Finder drop-in uploads to SSH panes, and generalized local + SSH bookmarks.
- Added bounded, cancellable SFTP prefix reads (`read_file_prefix`) powering debounced (`150 ms`) on-demand remote Quick Look previews for text/code/Markdown/Mermaid/Diff/ANSI logs (`<= 256 KiB`, zero remote Markdown image fetches) and in-memory images (`<= 4 MiB` via `ImageCache::load_scaled_with_limits` with zero local disk temp files and zero-download oversized/media/PDF/ZIP metadata fallbacks).
- Enabled external macOS Finder drop-in uploads onto readable remote SSH panes/folders/`..` (cross-volume Copy default, `⌘` Move, `⌥`/`⌥+⌘` Copy, ephemeral Copy-only).
- Generalized user bookmarks to `Location` across `⌘D`, the `[SSH]`-badged Bookmarks popover, backward-compatible `state.conf` persistence (keeping startup local-only), and the macOS Dock right-click menu.

---

## Completed Changes (v0.5.1)

*(Read-only Midnight Commander-style `.zip` browsing, bounded selective extraction, and in-memory Quick Look previews built on the existing pure-Rust ZIP/ZIP64 Central Directory parser, the generic `Location` abstraction, and `rune-deflate` with zero new third-party crates.)*

### Change 39: `zip-virtual-browsing` *(v0.5.1 — Completed & Archived)*
**Goal**: Enter local `.zip` archives as read-only virtual folders with bounded Central Directory indexing and zero payload decompression.
- Extended `Location` with `Location::Zip(ZipPath)` and built `src/zip_fs.rs` on the pure-Rust ZIP/ZIP64/SFX Central Directory parser with strict caps (`16 MiB` CD bytes, `100,000` entries), safe path normalization (excluding `..` traversal and NUL bytes), synthesized intermediate directories, and a bounded 2-slot `(path, len, mtime)` index cache.
- Enabled entering local `.zip` archives (`Return` / double-click / `Open`), subdirectory navigation, `..` / `Backspace` / `⌘↑` / `Exit Archive` return to the enclosing local folder with the `.zip` re-selected, `[ZIP]` pane header badge, FSEvents parent-directory invalidation for external archive edits/deletions, and prompt cache eviction on archive exit, `⌘W` standby, and `⌘Q` quit.

### Change 40: `zip-selective-extract-and-preview` *(v0.5.1 — Completed & Archived)*
**Goal**: Copy-only selective extraction and bounded on-demand Quick Look previews for entries inside virtual `.zip` panes.
- Added `src/zip_extract.rs` (reusing `rune-deflate` from the pinned Rune workspace with zero new crates) providing Local File Header validation, streaming `Store`/`Deflate` decompression, incremental CRC-32 and exact-size verification, ZIP-bomb output bounds, safe relative symlink checks, and POSIX permission/mtime preservation.
- Enabled Copy-only selective extraction from `.zip` panes to local or remote SSH destinations via `F5`, Copy-only in-app drag-and-drop (never handing off to macOS `drag_out`), and `⌘C` → `⌘V` (streaming `.zip` → SSH directly over SFTP with zero temp files), with inline conflict resolution, determinate progress, `Escape` cancellation cleanup, `.zip` context-menu actions, and explicit read-only refusal feedback when attempting to copy, move, paste, or drop into a `.zip` pane.
- Added debounced (`35 ms`), cancellable on-demand Quick Look previews for unencrypted `Store`/`Deflate` `.zip` entries (`<= 256 KiB` text/code/Markdown/Mermaid/Diff/ANSI logs with early stop and `<= 4 MiB` in-memory images with zero temp files) plus zero-decompression archive metadata fallbacks for ineligible, encrypted, unsupported-method, oversized, or corrupt entries.

### Maintenance: Off-UI-Thread State Persistence *(v0.5.1 — Completed)*
- Added a serialized, coalescing on-demand background writer (`AsyncStateWriter` in `src/state_store.rs`) wired into Rune's `App::on_quit_cleanup`, eliminating main-thread `fsync` stalls during `on_close`, `on_quit`, and preference toggles while keeping idle thread count and CPU usage at zero.

---

## Completed Changes (v0.5.2)

### Change 41: `harden-remote-entry-names` *(v0.5.2 — Completed & Archived)*
**Goal**: Treat remote SFTP directory listings as untrusted input to prevent path traversal and symlink-overwrite attacks during remote browsing and transfers.
- Validated every SFTP directory entry name as a single non-empty POSIX path component (rejecting `.`, `..`, `/`, and NUL bytes) across pane listings, recursive downloads, recursive remote-to-remote copies, and recursive remote deletion, failing closed while keeping the SSH session cached.
- Added defense-in-depth child-name checks in recursive transfer workers and switched local downloads (`O_CREAT | O_EXCL`) and remote-to-remote destinations (`SSH_FXF_CREAT | SSH_FXF_EXCL`) to exclusive file creation.

### Maintenance: Rune Bump, Devtools Gating, and Ops Hardening *(v0.5.2 — Completed)*
- Bumped pinned `simosako/rune` onto upstream `611e6fb189` (`0e22b731c6`), retiring fork patches for `#11989` and `#11902` (leaving only `#12117` in [`design/rune-patches.md`](rune-patches.md)).
- Gated devtools scenes and headless CLI detection, replaced the fixed SSH stderr drain sleep with a bounded condvar wait, shared `TempPathGuard` across staging overwrite paths, and added OGP images.

---

## Completed Changes (v0.5.3)

*(Note: `v0.5.3` also optimized GitHub Actions CI/release workflows by skipping non-code paths, fixing `actionlint` warnings, parallelizing `arm64`/`x86_64` builds, and removing the duplicate test job.)*

### Change 42: `external-editor-and-new-file` *(v0.5.3 — Completed & Archived)*
**Goal**: Complete everyday editing workflows by creating empty files in place and opening local files or folders directly in a configured macOS editor without leaving zeropane.
- Added `src/editor.rs` mirroring the zero-startup-scan `Terminal App…` architecture (`zeropane -> Editor App…`, curated GUI editor catalog covering `Visual Studio Code`, `Cursor`, `Zed`, `Sublime Text`, `BBEdit`, `CotEditor`, `Nova`, `Xcode`, `Windsurf`, and `TextEdit`, custom `.app` selection via `Choose Other…`, and atomic `editor_app=` persistence in `state.conf`).
- Wired `F4` (`File -> Open in <Editor>` / `Open in Editor…`, context menus, and `[F4] Edit` status-bar hint) to launch selected local files or regular directories off the UI thread via `/usr/bin/open -a`, auto-opening the picker when unconfigured and launching pending targets immediately upon selection.
- Added inline `New File` creation (`⌥⌘N` / `⇧F4`, `File -> New File`, and writable pane background context menus) across local panes (`O_CREAT | O_EXCL` with non-destructive `UndoEntry::CreateFile` allowing `⌘Z` removal only for still-empty 0-byte regular files) and remote SSH panes (SFTP exclusive upload, no local undo), auto-selecting the new file and refusing read-only `.zip` panes.

---

## Completed Changes (Unreleased / Post-v0.5.3)

### Change 43: `dual-pane-layout-shortcuts` *(Unreleased — Completed & Archived)*
**Goal**: Fast, JIS/US-friendly dual-pane layout alignment and swapping with zero extra I/O or background polling.
- Added **Swap Panes** (`⌘U`, `View -> Swap Panes`) to exchange the left and right panes instantaneously in memory (zero disk/network I/O for already-loaded panes) across `Local`, `SSH`, and virtual `.zip` locations — preserving entries, selection, scroll offset, sort order, quick filter state, history stacks, and completed directory sizes while keeping active keyboard focus on the same physical side and closing any open Quick Look preview first.
- Handled in-flight background work safely during swaps by cancelling pane size jobs without discarding completed sizes, re-dispatching in-flight directory loads/refreshes and mid-handshake SSH connects onto their swapped side with `load_gen` fencing on both panes, flipping active batch-transfer `source_pane` references, synchronizing FSEvents watchers, and keeping persisted local fallback paths and per-pane sort settings aligned.
- Added **Match Opposite Pane** (`⇧⌘U`, `View -> Match Opposite Pane`) to navigate the opposite pane to the active pane's location (`Local`, `SSH`, or `.zip`) off the UI thread — closing Quick Look first, preserving active focus and opposite-pane sort order, recording Back history, clearing opposite-pane quick filter, selecting the active non-parent entry when present, reusing active SSH sessions / cached `.zip` indexes, and no-oping cleanly when already matched or when the active pane is in an error state.
- Exposed both actions in the native macOS `View` menu with `keys_first` shortcuts (identical ergonomics on JIS and US layouts), yielding cleanly to focused inline text inputs and modal confirmation banners.

---

## Planned Roadmap (In Priority Order)

1. **Metadata-Based Directory Comparison (`Compare Directories`)**
   - **Zero-Extra-I/O Comparison**: Compare the already-loaded file listings of the left and right panes purely by **filename, size, and modified timestamp** — avoiding file reads or hash calculations so comparisons remain instant even across Local ↔ SSH/SFTP panes.
   - **Auto-Selection for Fast Sync (`F5`)**: Automatically highlight/select entries that exist only on one side or are newer, enabling users to review differences and immediately transfer them with `F5`.
   - **Open Design & UX Questions (To Be Resolved in OpenSpec)**:
     - **Directionality & Selection Model**: Decide whether comparison selects differences in the active pane only, selects/highlights both sides simultaneously, or offers a clear way to pick transfer direction (`Left → Right` vs. `Right → Left`) before pressing `F5`.
     - **Comparison Rules & Edge Cases**: Define timestamp granularity / clock-skew tolerance (especially across local APFS vs. remote SSH/SFTP servers), directory and symlink treatment, and behavior with hidden-files toggle or active quick filters.
     - **UI Feedback**: Determine whether standard multi-selection plus a status-bar summary is sufficient or whether lightweight visual diff indicators / a dismissible comparison banner are needed.

2. **SSH Follow-ups (As Needed)**
   - **Interactive Authentication Prompts**: Optional `SSH_ASKPASS` support for passwords/passphrases and first-time host-key verification if needed beyond pre-configured non-interactive `~/.ssh/config` setups.
   - **SSH Open in Terminal**: Optional support for opening a remote SSH pane's host and directory directly in the user's configured macOS terminal app.
