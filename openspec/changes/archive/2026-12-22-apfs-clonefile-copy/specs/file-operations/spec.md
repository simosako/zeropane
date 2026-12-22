## ADDED Requirements

### Requirement: macOS APFS Copy-on-Write fast-clone file copying
When copying a regular file to a destination on the same macOS APFS volume (via cross-pane copy, clipboard paste-copy, in-app or external drag-and-drop copy, Keep Both, staged Overwrite, or recursive directory and `.app` bundle copies), the application SHALL use macOS APFS Copy-on-Write cloning (`clonefile`) so regular files copy without full data duplication while falling back transparently to standard copying when cloning is inapplicable or unsupported.

#### Scenario: Regular file copy on the same APFS volume uses Copy-on-Write cloning
- **WHEN** the user copies a regular file to a destination directory on the same APFS volume with no existing entry at the target path
- **THEN** the destination file is created via APFS Copy-on-Write cloning off the UI thread with identical contents and permissions, remains independent from the source on subsequent edits (modifying one does not alter the other), and leaves the source file intact

#### Scenario: Directory and macOS application bundle copies clone contained regular files while preserving symlinks
- **WHEN** the user copies a directory or `.app` bundle to a destination on the same APFS volume containing regular files, nested subdirectories (including read-only directories), and internal symbolic links
- **THEN** each regular file is cloned via APFS Copy-on-Write individually during recursive traversal, internal symbolic links are recreated as symbolic links without dereferencing their targets, directory permissions are preserved, and the destination tree matches the source tree

#### Scenario: Staged overwrite and Keep Both conflict resolution benefit from APFS cloning
- **WHEN** a same-volume APFS copy encounters a naming conflict and the user selects Keep Both or Overwrite
- **THEN** Keep Both creates the unique sibling copy via APFS cloning and Overwrite stages the APFS clone into a temporary path in the destination directory before atomically swapping it into place, preserving the existing target if staging fails

#### Scenario: Cross-volume or non-APFS copy falls back transparently to standard copying
- **WHEN** the user copies a regular file or directory across different volumes or onto a filesystem that does not support APFS cloning (such as exFAT, HFS+, or a network share)
- **THEN** the application falls back transparently to standard file copying with permission preservation without reporting a clone-unsupported error, and avoids repeating unsupported clone attempts for remaining entries in the same recursive copy

#### Scenario: Hard filesystem errors and unexpected destination collisions are not silently masked
- **WHEN** an APFS clone attempt fails due to a hard error such as an unexpected pre-existing destination path, missing source, insufficient permissions, read-only destination, or out-of-space condition
- **THEN** the operation surfaces a concise error without silently overwriting an existing file and cleans up any partial staging artifacts
