# Spec Delta

## MODIFIED Requirements

### Requirement: Finder-compatible .zip archive extraction with smart unwrapping
Users SHALL be able to extract a selected local `.zip` archive in the active pane off the UI thread using temporary staging, Archive Utility-style smart unwrapping, non-destructive unique naming on collision, and clear handling of empty, corrupt, or password-protected archives, while `Return` / double-click on a local `.zip` file enters read-only virtual `.zip` browsing and `Open with Default App` preserves native macOS `open_path` launching.

#### Scenario: Extract a .zip archive containing a single top-level directory or file
- **WHEN** a single local `.zip` file whose archive root contains exactly one non-`__MACOSX` entry (a single directory or a single file) is selected and the user invokes Extract (via context menu `Extract` or `File -> Extract`)
- **THEN** the entry is extracted directly into the active pane's current directory (preventing redundant `folder/folder` nesting) off the UI thread, affected panes refresh with the extracted entry selected and scrolled into view, the redo stack clears without pushing onto the undo stack, and the status bar confirms completion

#### Scenario: Extract a .zip archive containing multiple top-level entries into a wrapper folder
- **WHEN** a single local `.zip` file whose archive root contains 2 or more non-`__MACOSX` entries is selected and the user invokes Extract
- **THEN** all extracted entries are placed inside a single folder named after the archive stem (stripping `.zip` case-insensitively) in the active pane's current directory so loose files are not scattered into the pane, affected panes refresh with that wrapper folder selected, and the status bar confirms completion

#### Scenario: Extraction auto-renames colliding targets non-destructively
- **WHEN** extracting a `.zip` archive whose unwrapped single entry or wrapper folder name already exists in the active pane's current directory
- **THEN** extraction moves the staged result into the next unused macOS-style sibling name (such as `project 2` or `report 2.pdf`), leaving the pre-existing entry completely untouched

#### Scenario: Empty or password-protected or corrupt .zip archives fail cleanly without partial output
- **WHEN** the user invokes Extract on an empty `.zip` archive, a password-protected encrypted `.zip` archive, or a corrupt/invalid `.zip` file
- **THEN** the worker never blocks waiting for interactive terminal input, removes all temporary staging artifacts, leaves existing files untouched, and displays a concise notice or error in the status bar (noting empty archives or unsupported password-protected archives)

#### Scenario: Extract requires a single selected .zip file and keeps Enter native
- **WHEN** the user invokes `File -> Extract` while a non-`.zip` item, `..`, directory, multi-selection, or virtual `.zip` interior entry is selected, OR selects `Open with Default App` from a local `.zip` file's context menu
- **THEN** `File -> Extract` refuses safely with a concise notice without mutating disk state, and `Open with Default App` opens the `.zip` file via macOS native `open_path`

#### Scenario: Enter or double-click on a local .zip file enters virtual browsing instead of extracting
- **WHEN** a single local `.zip` file is selected and the user presses `Return` or double-clicks it
- **THEN** the active pane enters the `.zip` archive as a read-only virtual directory without automatically running full archive extraction or macOS native `open_path`
