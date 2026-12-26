# Spec Delta: quick-look-preview

## ADDED Requirements

### Requirement: Zero-download metadata-only Quick Look preview for remote SSH entries
When Quick Look previews an entry in a remote SSH pane (via `Space`, or `Return` / double-click on a remote regular file), the application SHALL render a structured metadata view immediately without downloading remote file contents, calculating recursive remote directory sizes, or invoking macOS Quick Look thumbnail generation.

#### Scenario: Previewing a remote SSH file renders metadata immediately with zero file download
- **WHEN** a regular file is selected in a remote SSH pane and the user opens Quick Look (`Space`, `Return`, or double-click)
- **THEN** the opposite pane renders a structured metadata view showing the entry icon, name, kind, formatted size, modified timestamp, permissions (when available), and remote `ssh://` location without transferring any remote file bytes over SFTP or requesting a macOS `QLThumbnailGenerator` thumbnail

#### Scenario: Previewing a remote directory or symlink renders metadata without recursive traversal
- **WHEN** a remote directory, remote symbolic link, or synthetic `..` row is previewed in Quick Look
- **THEN** the preview pane renders the structured metadata card immediately without running recursive remote directory size calculations or per-entry SFTP content reads

#### Scenario: Cursor movement in a remote pane updates metadata preview without network fetches
- **WHEN** Quick Look is open for a remote SSH pane and the user moves the selection cursor across entries
- **THEN** the opposite-pane metadata preview updates immediately to match the focused remote entry without issuing file-download RPCs or producing idle redraws once settled
