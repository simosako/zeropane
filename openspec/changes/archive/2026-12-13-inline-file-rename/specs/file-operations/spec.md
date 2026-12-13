# Spec Delta

## ADDED Requirements

### Requirement: Inline file and folder renaming
Users SHALL be able to rename the active pane's selected file, directory, or macOS `.app` bundle inline via `F2` with Finder-style stem pre-selection, safe validation, APFS case-only rename support, and off-thread execution that keeps affected panes and Quick Look synchronized.

#### Scenario: F2 starts inline rename with Finder-style base-name selection
- **WHEN** a file, directory, or `.app` bundle is selected in the active pane and the user presses `F2` while no conflict banner or busy file operation is active
- **THEN** the selected row's name cell turns into a focused single-line text editor prefilled with the entry's name, selecting the base name before the extension for regular files and `.app` bundles (or the full name for directories and extensionless dotfiles)

#### Scenario: Parent directory row cannot be renamed
- **WHEN** the synthetic `..` parent row is selected in the active pane and the user presses `F2`
- **THEN** no inline editor opens and the filesystem remains unchanged

#### Scenario: Submitting a valid new name renames the entry off the UI thread
- **WHEN** the user enters a valid unused name in the inline rename editor and presses `Return`
- **THEN** the inline editor closes, the entry is renamed on disk off the UI thread, all panes showing the parent directory refresh with the renamed entry selected, and the status bar confirms completion

#### Scenario: Case-only rename succeeds on macOS APFS
- **WHEN** the user changes only the letter casing of an entry's name (such as `readme.md` to `README.md`) and presses `Return`
- **THEN** the rename succeeds without reporting a false name collision and the refreshed pane displays the updated casing

#### Scenario: Invalid name or collision with another entry keeps the editor open
- **WHEN** the user submits an empty name, `.`, `..`, a name containing `/` or NUL, or a name already used by a different entry in the same directory
- **THEN** no filesystem mutation occurs, the inline editor remains open with the user's text preserved, and a concise error message is surfaced

#### Scenario: Escape, unchanged name, or focus change cancels cleanly
- **WHEN** the user presses `Escape`, submits the exact unchanged name, switches panes, or clicks another row during inline renaming
- **THEN** the inline editor closes without modifying the filesystem, focus returns to the pane workspace, and idle windows produce zero redraws

#### Scenario: Renaming synchronizes Quick Look and opposite-pane directory paths
- **WHEN** a file currently shown in Quick Look is renamed (or a directory currently open in the opposite pane is renamed)
- **THEN** the Quick Look preview reloads for the renamed file path (and an opposite pane inside the renamed directory updates its path and refreshes cleanly)
