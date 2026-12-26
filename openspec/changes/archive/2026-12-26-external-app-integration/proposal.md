# Proposal

## Why

Users switching from macOS Finder to zeropane frequently need to paste absolute file paths into terminals, editors, or issue trackers (`⌥⌘C`) and jump directly to a file or folder in Finder for macOS-specific workflows (AirDrop, Tags, Get Info, iCloud sharing). Adding native **Copy Path (`⌥⌘C`)** and **Reveal in Finder (`⌥⌘R`)** complements zeropane's existing `Open in Terminal` workflow with zero extra dependencies and zero idle overhead.

## What Changes

- **Copy Path (`⌥⌘C`)**:
  - Copy the absolute POSIX path of the active pane's selected entry (or newline-separated absolute POSIX paths for multi-selections in display order) as plain text (`Tx::copy`, without file URLs so pasting into terminals/editors yields raw paths and `⌘V` inside zeropane does not treat it as a file transfer).
  - When `⌥⌘C` or `Edit -> Copy Path` is invoked with no real entry selected (e.g., cursor on `..` or inside an empty directory), fall back to copying the active pane's current directory path.
  - Expose `Edit -> Copy Path` (`⌥⌘C`, `keys_first`) in the macOS menu bar alongside standard Edit items without duplicating or disrupting standard macOS menus.
  - Expose `Copy Path` (`⌥⌘C`) in single-entry right-click menus, `Copy N Paths` (`⌥⌘C`) in multi-selection batch context menus, and `Copy Folder Path` in empty pane background context menus.
- **Reveal in Finder (`⌥⌘R`) & Open in Finder**:
  - Launch `/usr/bin/open -R <paths...>` off the UI thread to reveal selected file(s), folder(s), or `.app` bundle(s) in macOS Finder without blocking the UI thread or prompting for AppleScript/Automation permissions.
  - Launch `/usr/bin/open <dir>` off the UI thread to open a pane's current directory in Finder when triggered from an empty pane background menu (`Open in Finder`) or when `File -> Reveal in Finder` (`⌥⌘R`) is invoked with no real entry selected (e.g., cursor on `..` or an empty directory).
  - Expose `File -> Reveal in Finder` (`⌥⌘R`, `keys_first`) in the macOS menu bar alongside `Open in <Terminal>` (`⌃⌘T`).
  - Expose `Reveal in Finder` (`⌥⌘R`) in single-entry and multi-selection right-click menus, and `Open in Finder` in empty pane background context menus (disabled when the pane is in a directory load error state).
  - Surface concise status bar confirmation or explicit error notices on failure, and keep headless runs and automated tests completely free of external Finder process spawns.

## Capabilities

### New Capabilities
<!-- None: this extends existing directory-browsing and dual-pane-workspace capabilities, matching the structure used by open-in-terminal. -->

### Modified Capabilities
- `directory-browsing`: Extend pane and row context menus with `Copy Path` / `Copy N Paths` / `Copy Folder Path` and `Reveal in Finder` / `Open in Finder`, add plain-text POSIX path copying (`⌥⌘C`), and add off-UI-thread Finder reveal/open launching (`⌥⌘R`) with explicit error reporting and headless safety.
- `dual-pane-workspace`: Add `File -> Reveal in Finder` (`⌥⌘R`) and `Edit -> Copy Path` (`⌥⌘C`) to the macOS menu bar cleanly alongside standard macOS menus.

## Impact

- **New module**: `src/finder.rs` — focused, zero-dependency helper module for plain-text POSIX path formatting, `/usr/bin/open` / `/usr/bin/open -R` argument builders, off-UI-thread Finder launching with explicit error types, and unit tests.
- **Modified modules**:
  - `src/menu.rs` — add `File -> Reveal in Finder` (`⌥⌘R`) and `Edit -> Copy Path` (`⌥⌘C`) with `keys_first` shortcuts and unit tests.
  - `src/app.rs` — add `copy_path_to_clipboard` / `copy_pane_path_to_clipboard`, `reveal_selected_in_finder` / `open_pane_in_finder`, `⌥⌘C` & `⌥⌘R` key capture handling, context menu items and action dispatch, status bar feedback, window-closed standby guards, and unit/runtime tests.
  - `src/main.rs` — register `mod finder;`.
  - `README.md` — document `⌥⌘C` (Copy Path) and `⌥⌘R` (Reveal in Finder) shortcuts and features.
- **Dependencies & Safety**: Zero new crates, zero `unsafe` code (`#![deny(unsafe_code)]` preserved), zero background polling timers, and zero idle CPU/GPU overhead.
