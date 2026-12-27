# Spec Delta

## REMOVED Requirements

### Requirement: Zero-download metadata-only Quick Look preview for remote SSH entries
**Reason**: Phase 3 (`ssh-remote-quick-look`) upgrades remote SSH Quick Look from metadata-only to bounded, debounced on-demand content previews for text, code, Markdown, Mermaid, Diff, ANSI logs, and bounded images while preserving zero-download metadata fallback for unsupported and oversized entries.
**Migration**: Remote SSH Quick Look behavior is now specified under `Bounded on-demand Quick Look preview for remote SSH entries` below.

## ADDED Requirements

### Requirement: Bounded on-demand Quick Look preview for remote SSH entries
When Quick Look previews an entry in a remote SSH pane, the application SHALL fetch strictly size-capped content off the UI thread after a short cursor debounce with cooperative cancellation—rendering text, code, Markdown, Mermaid, Diff, and ANSI logs up to `256 KiB` and decoding images up to `4 MiB` in memory—while keeping oversized, binary, media, PDF, ZIP, directory, and unactivated symlink entries on zero-download metadata cards.

#### Scenario: Remote text, code, Markdown, Mermaid, Diff, and ANSI log previews fetch at most 256 KiB
- **WHEN** the user previews a remote regular file classified as source code, plain text, Markdown, Mermaid, Diff/Patch, or ANSI log
- **THEN** after the debounce window the worker reads at most `256 KiB + 1` bytes over SFTP (stopping early without downloading the remainder of larger files), renders the content with the same syntax highlighting, rich Markdown/Mermaid/Diff/Log views, `Wrap` (`⌥Z`), and `Source`/`Split` controls as local previews (displaying a truncation banner when truncated, making zero extra SFTP requests for relative Markdown images, and falling back cleanly to binary metadata on NUL bytes or invalid UTF-8)

#### Scenario: Remote images within 4 MiB decode in memory without local disk staging
- **WHEN** the user previews a remote supported image file (PNG, JPEG, GIF, WebP, BMP, ICO, ICNS, SVG, or SVGZ) whose size is at most `4 MiB`
- **THEN** after the debounce window the worker reads the image bytes over SFTP into memory without creating temporary files on local disk, decodes them at display-bounded resolution (first frame only for animated images), renders the image centered and aspect-fitted with its dimensions, and falls back gracefully to metadata with a concise notice if decoding fails

#### Scenario: Oversized remote images stay on metadata without downloading payload bytes
- **WHEN** the user previews a remote image file larger than `4 MiB`
- **THEN** the application detects the size cap before transferring image payload bytes and renders the structured metadata card with a concise notice explaining that automatic preview download was skipped due to the `4 MiB` remote image limit

#### Scenario: Rapid cursor traversal debounces and cancels superseded remote preview reads
- **WHEN** Quick Look is open in a remote SSH pane and the user moves rapidly across multiple entries (or closes Quick Look, switches panes, navigates directories, or closes the window into standby)
- **THEN** a `150 ms` debounce prevents SFTP read RPCs for intermediate skipped rows, any already-running superseded SFTP preview read cancels cooperatively, stale outcomes are discarded, and settled previews produce zero idle redraws

#### Scenario: Remote directories, media, PDF, ZIP, and unsupported files remain zero-download metadata
- **WHEN** Quick Look previews a remote directory, synthetic `..` row, unactivated remote symbolic link, video, audio, PDF, `.zip` archive, or unsupported binary file
- **THEN** the preview renders the structured metadata card immediately with zero SFTP file-content downloads, zero recursive remote directory size calculations, and zero macOS `QLThumbnailGenerator` requests

#### Scenario: Remote preview read failure surfaces concise feedback without crashing
- **WHEN** reading a remote file for Quick Look fails due to permissions, a missing file, or a dropped SSH session
- **THEN** no crash occurs, broken transport sessions are evicted cleanly, and the preview pane surfaces a concise non-blocking error or metadata fallback notice
