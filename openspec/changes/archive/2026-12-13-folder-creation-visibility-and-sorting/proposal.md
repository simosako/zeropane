# Proposal

## Why

With v0.1.0 complete, everyday Finder workflows in zeropane still hit three friction points that force users back to Finder or Terminal: creating a new folder, hiding or revealing dotfiles on demand, and sorting a pane by size or modification date (for example viewing `~/Downloads` newest-first while keeping a project folder sorted alphabetically in the opposite pane). Adding these three core capabilities together completes the v0.2.0 Priority 1 milestone while preserving zeropane's lightweight, keyboard-first, zero-idle-redraw architecture.

## What Changes

- **New folder creation (`⇧⌘N` / `F7`)**: Add an inline new-folder creation bar inside the active pane (prefilled with a unique macOS-style `untitled folder` name selected for instant replacement), validating the name, creating the directory off the UI thread, refreshing panes viewing that directory, and selecting the newly created folder.
- **Hidden files (dotfiles) visibility toggle (`⇧⌘.`)**: Default to showing dotfiles (preserving current behavior) and allow toggling hidden-entry visibility on demand with zero disk I/O and zero duplicate entry memory via an in-memory move partition. Show a subtle clickable indicator in the top bar whenever dotfiles are hidden.
- **Per-pane interactive column sorting**: Allow each pane to sort independently by `Name`, `Size`, or `Date Modified` in ascending or descending order—keeping `..` pinned first and regular directories grouped before files/`.app` bundles—via clickable column headers and keyboard shortcuts (`⌃⌘1`, `⌃⌘2`, `⌃⌘3`), updating the active sort indicator (`^` / `v`) and preserving the selected entry and Quick Look synchronization.
- **Metadata & UI integration**: Capture raw `SystemTime` modification timestamps on `DirEntry` for accurate `Date Modified` sorting, wire macOS menu items (`File` / `View` or app menu integration without duplicating standard items), update deterministic headless verification scenes, and update `README.md` shortcuts documentation during implementation.

## Capabilities

### New Capabilities

### Modified Capabilities
- `file-operations`: Add non-blocking inline new-folder creation (`⇧⌘N` / `F7`) with name validation, collision checks, pane refresh, and automatic selection of the new folder.
- `directory-browsing`: Add dotfiles visibility toggling (`⇧⌘.`, visible by default) and per-pane independent column sorting (`Name`, `Size`, `Date Modified`, ascending/descending) while keeping `..` pinned first and directories grouped before files/`.app` bundles.
- `dual-pane-workspace`: Add a subtle top-bar hidden-files indicator (clickable to toggle) when dotfiles are hidden, preserve macOS standard menu integrity alongside new menu actions, and surface the new folder shortcut cleanly.

## Impact

- **Code**:
  - `src/fs.rs`: Add `modified_at: Option<SystemTime>` to `DirEntry`, introduce `SortColumn`, `SortDirection`, `SortSpec`, and `is_hidden_entry` + `sort_entries` helpers.
  - `src/pane.rs`: Add per-pane `sort: SortSpec` and zero-duplication `hidden_entries: Vec<DirEntry>` partition so hidden toggling and re-sorting happen in memory without disk I/O or cloning.
  - `src/ops.rs`: Reuse shared entry-name validation and add `OpOutcome::CreatedFolder { path }`, `default_new_folder_name`, and `execute_create_folder`.
  - `src/app.rs`: Add `show_hidden: bool` (default `true`), `new_folder: Option<NewFolderMeta>` + `new_folder_edit: TextEdit`, toggle/sort/create-folder actions, and keyboard routing (`⇧⌘N`, `F7`, `⇧⌘.`, `⌃⌘1`/`2`/`3`).
  - `src/ui.rs` & `src/main.rs`: Render inline new-folder creation bar, clickable sorted column headers with dynamic `^`/`v` arrows, top-bar hidden indicator pill, macOS menu items, and deterministic headless verification scenes.
- **Dependencies**: Zero new crate dependencies (`std` + existing Rune APIs only).
- **Performance & Memory**: Zero idle redraws, zero background polling, zero disk I/O on hidden toggle or re-sort, and zero duplicated `DirEntry` allocations.
