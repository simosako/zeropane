# Spec Delta

## MODIFIED Requirements

### Requirement: Metadata fallback preview for non-text and non-image entries
Directories, macOS `.app` bundles, parent (`..`), binary files, unreadable files, unsupported file types, and non-previewable virtual `.zip` entries (directories, `..`, symbolic links, encrypted entries, unsupported compression methods, oversized images, PDF, media, nested `.zip`, and binaries) SHALL display a concise metadata view rather than raw binary bytes or an error crash.

#### Scenario: Binary or unsupported file shows metadata
- **WHEN** the user previews a binary file or an unsupported format (such as a `.dmg`, unsupported archive format like `.tar` or `.7z`, unsupported media container like `.mkv`, `.avi`, `.webm`, `.ogg`, or `.opus`, or executable)
- **THEN** the preview pane displays a structured metadata view showing the entry icon, name, kind, size, modified timestamp, permissions, and abbreviated path

#### Scenario: Directory or application bundle shows metadata
- **WHEN** the user previews a directory, parent (`..`), or macOS `.app` bundle
- **THEN** the preview pane displays a structured metadata view identifying it as a directory or macOS application with its metadata (`Kind`, `Contents` for directories, `Size` for directories and `.app` bundles, `Modified`, `Permissions`, and abbreviated `Location`)

#### Scenario: Virtual .zip archive entry shows zero-decompression archive metadata
- **WHEN** Quick Look previews a non-previewable entry inside a virtual `.zip` pane (such as a virtual directory, synthetic `..` row, archived symbolic link, encrypted entry, unsupported compression method, PDF, video, audio, nested `.zip` file, or unsupported binary)
- **THEN** the preview pane renders a structured metadata view immediately with zero payload decompression, zero recursive directory size calculations, and zero macOS `QLThumbnailGenerator` requests—displaying the entry's kind, uncompressed size (plus packed size, compression method, and encryption status when applicable), modified timestamp, permissions when present, archive-relative location, and a concise reason notice

#### Scenario: Unreadable file shows permission notice
- **WHEN** the user previews a file that cannot be read due to filesystem permissions or missing target
- **THEN** the application remains responsive and displays a concise error explanation inside the preview pane

## ADDED Requirements

### Requirement: Bounded on-demand Quick Look preview for virtual .zip entries
When Quick Look previews an eligible regular file inside a virtual `.zip` pane, the application SHALL decompress strictly size-capped content in memory off the UI thread after a short cursor debounce with cooperative cancellation—rendering text and rich text formats up to `256 KiB` and images up to `4 MiB` without temporary disk files—while falling back gracefully to archive metadata for ineligible, encrypted, oversized, binary, or corrupt entries.

#### Scenario: Virtual .zip text, code, Markdown, Mermaid, Diff, and ANSI log previews decompress at most 256 KiB
- **WHEN** the user previews an unencrypted `Store` or `Deflate` regular file inside a `.zip` pane classified as source code, plain text, Markdown, Mermaid, Diff/Patch, or ANSI log
- **THEN** after the debounce window the worker decompresses at most `256 KiB + 1` bytes into memory off the UI thread (stopping early without inflating the remainder of larger entries), renders the content with syntax highlighting, rich Markdown/Mermaid/Diff/ANSI views, `Wrap` (`⌥Z`), and `Source`/`Split` controls (displaying a truncation banner when truncated, making zero local disk or nested archive lookups for relative Markdown images, and falling back cleanly to archive metadata on NUL bytes or invalid UTF-8)

#### Scenario: Virtual .zip images within 4 MiB decode in memory without temporary files
- **WHEN** the user previews an unencrypted `Store` or `Deflate` supported image file (PNG, JPEG, GIF, WebP, BMP, ICO, ICNS, SVG, or SVGZ) inside a `.zip` pane whose uncompressed size is at most `4 MiB`
- **THEN** after the debounce window the worker decompresses the image bytes into memory with CRC-32 and size validation without creating temporary files on disk, decodes them at display-bounded resolution (first frame only for animated images), renders the image centered and aspect-fitted with its dimensions, and falls back gracefully to archive metadata with a concise notice if decoding or integrity verification fails

#### Scenario: Oversized virtual .zip images skip decompression and show archive metadata
- **WHEN** the user previews a supported image entry inside a `.zip` pane whose Central Directory uncompressed size exceeds `4 MiB`
- **THEN** the application detects the size cap before decompressing payload bytes and renders the structured archive metadata card immediately with a concise notice explaining that automatic preview decompression was skipped due to the `4 MiB` limit

#### Scenario: Rapid cursor traversal debounces and cancels superseded .zip preview reads
- **WHEN** Quick Look is open in a virtual `.zip` pane and the user moves rapidly across multiple entries (or closes Quick Look, switches panes, navigates directories, or closes the window into standby)
- **THEN** debouncing avoids decompressing intermediate skipped rows, any in-flight superseded decompression cancels cooperatively, stale results are discarded, and settled previews produce zero idle redraws

#### Scenario: Corrupt, modified-on-disk, encrypted, or unsupported-method .zip entries fail gracefully
- **WHEN** decompressing a `.zip` entry for Quick Look fails due to CRC-32 mismatch, truncated data, external archive modification, encryption, or an unsupported compression method
- **THEN** no crash occurs and the preview pane displays a structured archive metadata fallback (or concise error notice) explaining why content preview was unavailable
