# Proposal

## Why

Everyday file management and development workflows frequently require creating a new file on the spot (such as `.env`, `notes.md`, or a config file) and opening files or project folders directly in a preferred code or text editor without leaving zeropane. Today, `Return` only launches each file's macOS default handler and users must switch to Terminal or another app to create empty files or open files in their chosen editor.

## What Changes

- **External Editor Integration (`F4` & `zeropane > Editor App…`)**:
  - Add a zero-startup-scan macOS GUI editor catalog (`Visual Studio Code`, `Cursor`, `Zed`, `Sublime Text`, `BBEdit`, `CotEditor`, `Nova`, `Xcode`, `Windsurf`, `TextEdit`) plus custom `.app` bundle selection via `Choose Other…` (`NSOpenPanel`), mirroring the existing `Terminal App…` architecture.
  - Default the editor preference to unconfigured (`None`) and persist selections atomically to `state.conf` under `editor_app=` using a format forward-compatible with future CLI editor entries.
  - When unconfigured and the user invokes `F4`, `File -> Open in Editor…`, or a context-menu `Open in Editor…` action, automatically open the `Editor App…` picker popover and immediately launch the pending target(s) once an editor is chosen (whereas opening `zeropane > Editor App…` directly only updates the saved preference).
  - Launch the configured macOS editor off the UI thread via `/usr/bin/open -a <Editor.app> <paths...>` for single or multi-selected local regular files and regular directories (excluding `.app` bundles, `..`, remote SSH panes, and `.zip` panes, and enforcing a safe batch launch cap), reporting explicit errors without silent fallback.
  - Expose dynamic `Open in <Editor>` / `Open in Editor…` actions in the `File` menu (`F4`, `keys_first`), local row and multi-selection context menus, and local empty pane background context menus (targeting the pane's current directory), and include `[F4] Edit` in local bottom status-bar shortcut hints.
- **Inline New Empty File Creation (`⌥⌘N` / `⇧F4`)**:
  - Add an inline `New File` input bar beneath the active pane header (mutually exclusive with `New Folder`, inline rename, path jump, and popovers) triggered via `⌥⌘N`, `⇧F4`, `File -> New File`, or writable pane background context menus.
  - Start with an empty input and placeholder (`New file name (e.g. notes.md)`), validate entry names and collisions safely, create the 0-byte file atomically off the UI thread on both **local** panes (`O_CREAT | O_EXCL`) and **remote SSH** panes (reusing `RemoteFsBackend::upload_reader` with `exclusive: true`), refuse read-only `.zip` panes, refresh affected panes, auto-select the newly created file (ready for an immediate `F4`), and display the existing hidden-file notice when creating a dotfile while hidden files are toggled off.
  - Record local empty file creations on the in-memory Undo/Redo stack (`UndoEntry::CreateFile`), allowing `⌘Z` to delete the file **only if it is still a 0-byte regular file** (refusing Undo if modified or non-empty so user edits are never lost).

## Capabilities

### New Capabilities

<!-- None: all behaviors extend existing durable capabilities cleanly. -->

### Modified Capabilities

- `directory-browsing`: Add opening local files and regular directories in a configured macOS editor (`F4` and context menus), extend pane context menus with `New File` and `Open in <Editor>` / `Open in Editor…`, and persist `editor_app` in `state.conf` without startup scanning.
- `dual-pane-workspace`: Add `zeropane -> Editor App…` on-demand picker popover, `File -> New File` (`⌥⌘N`) and `File -> Open in <Editor>` / `Open in Editor…` (`F4`) menu bar actions, and `[F4] Edit` in local status bar shortcut hints.
- `file-operations`: Add inline new empty file creation (`⌥⌘N` / `⇧F4`), integrate `New File` into pane context menus, and extend bounded Undo/Redo with non-destructive `CreateFile` safety guards (removing only 0-byte regular files on Undo).
- `remote-ssh-file-operations`: Add inline new empty file creation over SFTP (`⌥⌘N` / `⇧F4`) without pushing entries onto local undo history.
- `zip-virtual-browsing`: Extend read-only archive mutation and local-only integration guards to refuse `New File` (`⌥⌘N` / `⇧F4`) and `Open in Editor` (`F4`) inside virtual `.zip` panes.

## Impact

- **New module**: `src/editor.rs` (curated macOS GUI editor catalog, on-demand discovery, `.app` bundle normalization, and off-thread `/usr/bin/open` launching; zero new crate dependencies and `#![deny(unsafe_code)]`).
- **Existing modules**: `src/state_store.rs`, `src/menu.rs`, `src/ops.rs`, `src/remote_ops.rs`, `src/app/{mod,external,input,navigation,operations}.rs`, `src/ui/{mod,overlays,pane}.rs`, `src/scenes.rs` (optional headless devtools scenes), and unit/headless UI tests.
- **Resource & Dependency Impact**: Zero new third-party crates, zero startup filesystem scans, zero background polling timers, and zero idle redraws once settled.
