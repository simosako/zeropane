# Spec Delta

## REMOVED Requirements

### Requirement: Phase 1 read-only and local-only action guards on remote panes
**Reason**: Phase 2 (`ssh-remote-file-ops`) enables remote file mutations, cross-pane transfers, remote clipboard copy/paste, and remote in-app drag-and-drop, replacing the temporary Phase 1 read-only guard requirement with focused local-only macOS action guards.
**Migration**: Remote file mutations, transfers, and in-app drag-and-drop are now specified in `remote-ssh-file-operations`; remaining local-only macOS action guards move to `Local-only macOS action guards on remote panes` below.

## ADDED Requirements

### Requirement: Local-only macOS action guards on remote panes
While remote SSH panes support Phase 2 remote file mutations, cross-pane transfers, clipboard paste, and in-app drag-and-drop, macOS local-only actions and unsupported external drag workflows SHALL remain cleanly disabled or refused with clear feedback whenever a remote pane is involved, without altering local-to-local workflows.

#### Scenario: Local-only macOS actions remain disabled on remote panes
- **WHEN** the active pane is a remote SSH pane and the user invokes `Compress` / `Extract`, `Reveal in Finder` (`⌥⌘R`), `Open in <Terminal>` (`⌃⌘T`), `Calculate Folder Size` (`⌃⌘S`), or `Toggle Bookmark` (`⌘D`)
- **THEN** no local `/usr/bin/ditto` archive job, Finder launch, terminal launch, remote recursive directory-size traversal, or remote bookmark mutation runs, and the status bar or disabled menu state communicates clearly that the action applies only to local folders

#### Scenario: External macOS drag-in and drag-out remain guarded on remote panes
- **WHEN** the user attempts to drop external macOS Finder files onto a remote SSH pane or drag remote SSH entries outside the zeropane window boundary
- **THEN** the external drop or external drag-out handoff is rejected cleanly with no file mutations or crash, while local-to-local external drag-and-drop and remote in-app drag-and-drop continue working cleanly

#### Scenario: Headless snapshot scenes and automated tests never spawn real SSH processes
- **WHEN** remote pane UI states, remote file operations, permanent-delete confirmations, or Connect to Server interactions are exercised inside headless snapshot scenes (`--scene`, `--snap`, `--tree`, `--script`) or automated tests
- **THEN** the application renders deterministic remote state and validates input cleanly without spawning `/usr/bin/ssh` against external hosts
