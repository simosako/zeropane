# Proposal

## Why

Inspecting files without launching external macOS applications is a core Finder workflow, and a dual-pane layout provides an ideal slot to preview the active pane's selected item directly in the opposite pane. Adding an on-demand Quick Look preview mode lets users rapidly scan source code, images, and file metadata with a single `Space` keypress while keeping zeropane fast, keyboard-driven, and light on memory and CPU.

## What Changes

- Add an opposite-pane Quick Look preview mode toggled with `Space` (left pane active previews in the right pane; right pane active previews in the left pane) and dismissed with `Space`, `Escape`, or the preview header's `[Space] Close Preview` button.
- Preserve the opposite pane's directory path, entries, selection cursor, and scroll offset while preview mode is active so closing Quick Look immediately restores the pane exactly as left.
- Automatically update the preview asynchronously off the UI thread whenever the active pane's selection changes (via keyboard navigation, row click, or directory navigation), using debounced latest-wins execution so rapid scrolling never blocks input or renders stale content.
- Render a Quick Look preview header matching `design/mock.jpg` (`Quick Look: <filename>`, size + file kind subtitle, file icon, and `[Space] Close Preview` badge/button) and three lightweight initial renderers:
  - **Text and source code** with syntax highlighting (via `rune-highlights` pinned to the same Rune revision), monospace typography, virtualized line rendering, and a bounded read cap with truncation notice.
  - **Images** (PNG, JPEG, GIF, WebP, BMP, ICO, SVG/SVGZ) decoded asynchronously at display-bounded resolution with aspect-fit framing, first-frame-only bounds, and pixel dimensions metadata.
  - **Metadata fallback** for directories, `.app` bundles, parent (`..`), binaries, unreadable files, and other unsupported file types.
- Close an active Quick Look preview automatically when switching panes with `Tab` so the newly focused pane immediately shows its directory listing, and surface `[Space] Quick Look` in the bottom status bar hints.

## Capabilities

### New Capabilities
- `quick-look-preview`: Opposite-pane Quick Look preview lifecycle (`Space` toggle, dismissal, non-destructive pane restoration), cursor-following asynchronous preview loading, bounded syntax-highlighted text/code rendering, scaled image rendering, and metadata fallback presentation.

### Modified Capabilities
- `dual-pane-workspace`: Switching active focus with `Tab` dismisses any open Quick Look preview before activating the opposite pane, and the bottom status bar displays the `[Space] Quick Look` shortcut hint.

## Impact

- **Dependencies**: Adds `rune-highlights` from the same pinned Rune Git repository and commit `rev` (`cfb58d28f7ac4e3633835bc3104ff0ae0c290b81`); uses existing `rune` APIs (`Latest<T>`, `ImageCache::file_scaled_with_limits`, `rich`, `Span`, `TextStyle::mono()`, `virtual_rows`).
- **Source modules**:
  - New `src/preview.rs` (preview state model, file classification, bounded text reader & syntax highlighting mapper, metadata extraction, async load worker).
  - Updated `src/app.rs` (preview toggle/close/refresh hooks, `Space`/`Escape` key handling, `Latest<PreviewPayload>` + `ImageCache` wiring via `setup`/`poll`).
  - Updated `src/theme.rs` (preview surface palette, monospace code typography, dark syntax-highlighting token color palette).
  - Updated `src/ui.rs` (swap `pane_shell` / `pane_body` into Quick Look preview view when the pane is the preview target; status bar hint update).
  - Updated `src/main.rs` (`AppSpec::setup` / `AppSpec::poll` wiring and deterministic Quick Look headless scenes for code, image, and metadata verification).
- **Resource discipline**: Strict read cap (256 KiB) and per-line display cap for text, scaled first-frame-only image decoding dropped on close/switch, virtualized code lines, and zero idle polling (`at-rest frames 0`).
