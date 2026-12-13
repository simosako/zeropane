# Proposal

## Why

Renaming files, folders, and `.app` bundles is one of the most frequent Finder workflows, yet zeropane currently only supports copy, move, and Trash deletion. Adding fast, keyboard-first inline renaming (`F2`) directly inside the active pane's selected row completes the core daily file-management loop without adding modal dialogs, new dependencies, or idle CPU overhead.

## What Changes

- **Inline file/folder rename (`F2`)**:
  - Pressing `F2` on any selected entry in the active pane (excluding the synthetic `..` parent row) converts the selected row's filename cell into a focused single-line inline `text_input` prefilled with the current entry name.
  - Matches macOS Finder initial selection ergonomics: selects the base name before the extension for regular files and `.app` bundles (e.g., `README` in `README.md`, `Notes` in `Notes.app`), and selects the full name for regular directories and extensionless dotfiles (e.g., `.gitignore`).
  - Pressing `Return` validates the new name and executes the rename off the UI thread:
    - Unchanged names close the editor cleanly as a safe no-op.
    - Rejects empty/whitespace-only names, `.`, `..`, names containing `/` or NUL, and collisions with distinct existing entries while keeping the inline editor open with a concise error notice so the user can fix or cancel.
    - Supports macOS APFS case-only renames (e.g., `readme.md` → `README.md`) without false collision errors by checking inode identity.
  - Pressing `Escape` (or switching panes, clicking another row, navigating directories, or opening a conflict prompt) cancels renaming without modifying the filesystem and restores normal row rendering (`at-rest frames 0`).
  - Upon completion, refreshes all panes displaying the parent directory with the renamed item selected, updates any opposite pane whose current path was inside a renamed directory, and synchronizes an open Quick Look preview if it was displaying the renamed entry.

## Capabilities

### New Capabilities
- *(None — extends existing `file-operations` capability.)*

### Modified Capabilities
- `file-operations`: Add inline file/folder renaming (`F2`) with Finder-style stem pre-selection, safe validation and APFS case-only rename support, off-thread execution, conflict protection, and automatic pane/Quick Look synchronization.

## Impact

- **Dependencies**: None (uses `std::fs::rename`, `std::os::unix::fs::MetadataExt` for APFS case-only inode checks, and Rune's built-in `text_input` / `TextEdit`).
- **Source modules**:
  - `src/ops.rs`: Add `RenameOutcome` (or extend `OpOutcome::Renamed { old_path, new_path }`), `validate_rename_name`, `rename_selection_end`, and `execute_rename` with APFS case-only rename handling.
  - `src/app.rs`: Add `RenameMeta` (`side`, `index`, `src_path`, `original_name`, `error`) + `rename_edit: TextEdit` on `AppState`, `start_rename` (`F2`), `submit_rename`, `cancel_rename`, `F2` routing in `on_key_capture`, and post-rename pane + Quick Look refresh.
  - `src/ui.rs`: Render the inline single-line `text_input` inside the active selected row of `virtual_entry_list` (including `rename` state in `virtual_rows_version` only while renaming), surface inline validation errors in the status bar, and keep normal rows zero-overhead when not renaming.
  - `src/main.rs`: Add a deterministic headless scene (`inline-rename`) for visual/layout verification.
  - Unit and headless `Runtime` tests in `src/ops.rs`, `src/app.rs`, and `src/ui.rs`.
