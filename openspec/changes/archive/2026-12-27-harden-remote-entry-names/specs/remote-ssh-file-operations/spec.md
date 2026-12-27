# Spec Delta

## ADDED Requirements

### Requirement: Recursive remote transfers stay inside the chosen destination
Recursive downloads, remote-to-remote copies and moves, and recursive remote deletions SHALL only create, write, or remove entries inside the user-selected source or destination tree. An entry name from the server SHALL never redirect an operation to an absolute path or outside that tree.

#### Scenario: Downloading a folder with a traversal entry name writes nothing outside the destination
- **WHEN** the user downloads a remote folder and the server reports a child entry named `../../outside.txt` or `/Users/me/.zshrc`
- **THEN** the transfer fails with a concise invalid-entry-name error, no file is created or modified outside the chosen local destination, partially created destination artifacts are cleaned up as for any failed transfer, and a Move keeps all source entries

#### Scenario: Remote-to-remote copy with a traversal entry name writes nothing outside the destination
- **WHEN** the user copies a folder from one SSH location to another and the source server reports a child entry whose name contains `/` or equals `..`
- **THEN** the transfer fails with a concise invalid-entry-name error and no entry is created or modified outside the chosen destination directory on the destination host

#### Scenario: Recursive remote deletion never removes entries outside the selected folder
- **WHEN** the user permanently deletes a remote folder and the server reports a child entry whose name contains `/` or equals `..`
- **THEN** the deletion stops with a concise invalid-entry-name error and no entry outside the selected folder is removed

### Requirement: Remote transfers never write through pre-existing destination entries
Every file a remote download or remote-to-remote copy writes SHALL be newly created at its destination path. If a file or symbolic link already exists at that path, the transfer of that entry SHALL fail instead of truncating, overwriting, or following it. Overwrites chosen by the user SHALL continue to go through temporary staging.

#### Scenario: Duplicate name planted as a symlink is not written through on download
- **WHEN** a remote folder being downloaded lists the same entry name twice, first as a symbolic link pointing at an existing local file and then as a regular file
- **THEN** the transfer fails on the second entry, and the file the symbolic link points to keeps its original contents

#### Scenario: Duplicate name planted as a symlink is not written through on a remote-to-remote copy
- **WHEN** a remote folder being copied to another SSH location lists the same entry name twice, first as a symbolic link and then as a regular file
- **THEN** the transfer fails on the second entry, and no data is written through the symbolic link on the destination host

#### Scenario: User-chosen Overwrite still replaces the existing destination
- **WHEN** the user resolves a download or remote copy conflict with `Overwrite`
- **THEN** the incoming entry is written into a fresh temporary staging path and then replaces the existing destination, exactly as before this change
