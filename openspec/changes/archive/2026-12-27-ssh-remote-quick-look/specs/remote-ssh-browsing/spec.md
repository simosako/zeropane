# Spec Delta

## MODIFIED Requirements

### Requirement: On-demand remote symbolic link resolution
Remote directory listings SHALL avoid issuing per-entry `STAT` round trips for symbolic links, resolving symlink targets on demand only when the user explicitly activates a symlink row.

#### Scenario: Listing a remote directory containing symlinks performs zero per-entry stat calls
- **WHEN** a remote directory containing symbolic links is loaded
- **THEN** the directory listing completes using only directory-read metadata without issuing individual follow-up stat requests per symlink entry

#### Scenario: Activating a remote symlink resolves its target on demand
- **WHEN** the user presses `Return` or double-clicks a remote symbolic link entry
- **THEN** the application resolves the symlink target off the UI thread, navigating into the target directory if it resolves to a directory, opening bounded Quick Look preview if it resolves to a regular file, or surfacing a concise broken-symlink error notice without crashing

## REMOVED Requirements

### Requirement: Local-only macOS action guards on remote panes
**Reason**: Phase 3 (`ssh-remote-quick-look`) enables remote SSH directory bookmarks (`⌘D`) and external macOS Finder drop-in uploads onto remote panes, narrowing the remaining remote guards to local-only macOS actions and external drag-out.
**Migration**: Remaining guards move to `Local-only macOS action and drag-out guards on remote panes` below.

## ADDED Requirements

### Requirement: Local-only macOS action and drag-out guards on remote panes
While remote SSH panes support remote file mutations, bounded Quick Look, remote bookmarks, and external Finder drop-in uploads, local-only macOS actions and external macOS drag-out from remote panes SHALL remain cleanly disabled or refused with clear feedback without altering local-to-local workflows.

#### Scenario: Local-only macOS actions remain disabled on remote panes
- **WHEN** the active pane is a remote SSH pane and the user invokes `Compress` / `Extract`, `Reveal in Finder` (`⌥⌘R`), `Open in <Terminal>` (`⌃⌘T`), or `Calculate Folder Size` (`⌃⌘S`)
- **THEN** no local `/usr/bin/ditto` archive job, Finder launch, terminal launch, or remote recursive directory-size traversal runs, and the status bar or disabled menu state communicates clearly that the action applies only to local folders

#### Scenario: External macOS drag-out remains guarded on remote panes
- **WHEN** the user drags remote SSH entries outside the zeropane window boundary
- **THEN** no external macOS `NSDraggingSession` drag-out handoff is initiated and the drag ends cleanly with no file mutations or crash, while local-to-local external drag-and-drop, remote in-app drag-and-drop, and external Finder drop-in uploads onto remote panes continue working cleanly

#### Scenario: Headless snapshot scenes and automated tests never spawn real SSH processes
- **WHEN** remote pane UI states, remote Quick Look previews, remote bookmarks, external drop-in uploads, permanent-delete confirmations, or Connect to Server interactions are exercised inside headless snapshot scenes (`--scene`, `--snap`, `--tree`, `--script`) or automated tests
- **THEN** the application renders deterministic remote state and validates input cleanly without spawning `/usr/bin/ssh` against external hosts
