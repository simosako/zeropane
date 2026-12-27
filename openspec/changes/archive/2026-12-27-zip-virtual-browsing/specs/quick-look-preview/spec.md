# Spec Delta

## MODIFIED Requirements

### Requirement: Metadata fallback preview for non-text and non-image entries
Directories, macOS `.app` bundles, parent (`..`), binary files, unreadable files, unsupported file types, and Phase 1 virtual `.zip` interior entries SHALL display a concise metadata view rather than raw binary bytes or an error crash.

#### Scenario: Binary or unsupported file shows metadata
- **WHEN** the user previews a binary file or an unsupported format (such as a `.dmg`, unsupported archive format like `.tar` or `.7z`, unsupported media container like `.mkv`, `.avi`, `.webm`, `.ogg`, or `.opus`, or executable)
- **THEN** the preview pane displays a structured metadata view showing the entry icon, name, kind, size, modified timestamp, permissions, and abbreviated path

#### Scenario: Directory or application bundle shows metadata
- **WHEN** the user previews a directory, parent (`..`), or macOS `.app` bundle
- **THEN** the preview pane displays a structured metadata view identifying it as a directory or macOS application with its metadata (`Kind`, `Contents` for directories, `Size` for directories and `.app` bundles, `Modified`, `Permissions`, and abbreviated `Location`)

#### Scenario: Virtual .zip archive entry shows zero-decompression archive metadata
- **WHEN** Quick Look previews an entry inside a virtual `.zip` pane in Phase 1 (including regular files, virtual directories, symlinks, encrypted entries, or `..`)
- **THEN** the preview pane renders a structured metadata view immediately with zero payload decompression, zero recursive directory size calculations, and zero macOS `QLThumbnailGenerator` requests—displaying the entry's kind, uncompressed size (plus packed size, compression method, and encryption status when applicable for archive files), modified timestamp, permissions when present, and archive-relative location

#### Scenario: Unreadable file shows permission notice
- **WHEN** the user previews a file that cannot be read due to filesystem permissions or missing target
- **THEN** the application remains responsive and displays a concise error explanation inside the preview pane
