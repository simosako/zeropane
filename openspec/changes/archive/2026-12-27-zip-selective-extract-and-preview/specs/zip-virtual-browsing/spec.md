# Spec Delta

## ADDED Requirements

### Requirement: Bounded streaming ZIP payload decompression and integrity verification
When reading or extracting file payloads from a local `.zip` archive, the application SHALL seek directly to each entry's Local File Header using indexed Central Directory metadata, decompress `Store` and `Deflate` payloads incrementally with bounded memory, enforce exact decompressed size and CRC-32 integrity checks, and reject encrypted or unsupported compression methods cleanly without crashing or prompting for passwords.

#### Scenario: Stored and Deflate entries decompress with CRC-32 and length verification
- **WHEN** the application extracts a regular file stored with ZIP compression method `0` (`Store`) or `8` (`Deflate`)
- **THEN** the worker validates the entry's Local File Header, streams decompressed bytes in bounded chunks while computing an incremental CRC-32 checksum, verifies that the decompressed byte count matches the Central Directory uncompressed size and that the CRC-32 matches, and fails without leaving partial output if either check fails

#### Scenario: ZIP-bomb and header-mismatch streams are stopped strictly at declared bounds
- **WHEN** a malformed or adversarial `.zip` entry emits more decompressed bytes than its Central Directory uncompressed size (or exceeds a preview read cap)
- **THEN** streaming decompression stops immediately at the bound without unbounded memory or disk allocation, deletes any partial destination file, and surfaces a concise integrity error

#### Scenario: Encrypted entries and unsupported compression methods fail cleanly
- **WHEN** the user attempts to extract or preview an encrypted `.zip` entry or an entry compressed with an unsupported method (such as Deflate64, BZip2, LZMA, or Zstd)
- **THEN** the application does not prompt for a password, does not crash, leaves destination files untouched, and reports a concise explanation naming the encryption or compression method limitation

### Requirement: Copy-only selective extraction from virtual .zip panes
Users SHALL be able to selectively copy (extract) one or more selected files or virtual subdirectories from a `.zip` pane into a local or remote SSH destination via `F5` (Copy to Opposite Pane), in-app drag-and-drop, or clipboard copy-paste (`⌘C` → `⌘V`), with inline destination conflict resolution, live progress reporting, cooperative cancellation, and safe path/permission/symlink handling while leaving the source `.zip` archive untouched.

#### Scenario: F5 copies selected file or virtual folder from a .zip pane to a local opposite pane
- **WHEN** a pane is browsing inside a `.zip` archive with one or more files or virtual folders selected and the opposite pane is a readable local directory, and the user presses `F5` (or picks `Copy to Opposite Pane` from the context menu)
- **THEN** the selected entries are extracted off the UI thread directly into the opposite pane's directory preserving relative folder hierarchy, safe POSIX permission bits (excluding setuid/setgid/sticky bits), and best-effort modification timestamps, the opposite pane refreshes with the extracted item selected, the source `.zip` archive remains untouched, and the status bar confirms completion

#### Scenario: F5 copies selected file or virtual folder from a .zip pane directly to a remote SSH opposite pane
- **WHEN** a pane is browsing inside a `.zip` archive with one or more files or virtual folders selected and the opposite pane is a readable remote SSH directory, and the user presses `F5`
- **THEN** the selected entries stream off the UI thread from the `.zip` archive into the remote SSH directory over SFTP without creating temporary local staging files, the remote pane refreshes upon completion, and the source `.zip` archive remains untouched

#### Scenario: Selective extraction resolves destination conflicts via the inline conflict banner
- **WHEN** selective extraction from a `.zip` pane (`F5`, in-app drag-and-drop, or `⌘V`) encounters an existing file or folder with the same name in a local or remote destination directory
- **THEN** the inline conflict banner appears offering `Keep Both` (auto-renaming non-destructively), `Overwrite` (using safe backup-swap staging), `Skip` and `Apply to All` (for multi-item batches), and `Cancel`

#### Scenario: Selective extraction reports determinate byte progress and cleans up on cancellation
- **WHEN** selective extraction of large files or virtual folders runs past the progress reveal delay (`200 ms`) and the user either lets it finish or cancels via `Escape` / status bar `Cancel`
- **THEN** the status bar shows live transferred bytes against the total uncompressed byte count derived from the Central Directory, and cancelling stops decompression promptly at the next chunk boundary, removes any incomplete destination file or folder tree (preserving pre-existing overwrite targets and already-completed batch items), and settles with zero idle redraws

#### Scenario: Archived symbolic links inside extracted subtrees reject escaping targets safely
- **WHEN** selective extraction encounters an archived symbolic link entry
- **THEN** a relative symbolic link whose target stays within the extracted subtree is recreated safely without dereferencing, whereas an absolute symbolic link or a relative symbolic link that traverses outside the extracted root is rejected safely with a concise error without creating escaping links on disk

#### Scenario: Selective extraction excludes the synthetic parent row and refuses another .zip pane as destination
- **WHEN** the user invokes `F5` on the synthetic `..` row inside a `.zip` pane, or attempts to copy from a `.zip` pane into an opposite pane that is also inside a `.zip` archive
- **THEN** no extraction occurs and the status bar displays a concise non-crashing notice

### Requirement: Read-only archive mutation guards inside virtual .zip panes
While a pane is browsing inside a `.zip` archive, archive-mutating operations, drops targeting a `.zip` pane, move transfers out of a `.zip` pane, local-only macOS integrations, bookmarks, and startup persistence SHALL remain safely disabled or refused with concise feedback while Copy-only selective extraction (`F5`, in-app drag-and-drop, and `⌘C` → `⌘V`) operates cleanly without mutating the source archive.

#### Scenario: Archive-mutating shortcuts and move operations are refused inside .zip panes
- **WHEN** the active pane is inside a `.zip` archive and the user invokes `F2` (Rename), `F6` (Move), `F7` / `⇧⌘N` (New Folder), `F8` / `⌘⌫` (Trash/Delete), `⌘V` / `⌥⌘V` (Paste into the `.zip` pane), `Compress`, or `Extract`
- **THEN** no archive or filesystem mutation occurs, the archive remains untouched on disk, and a concise status notice explains that the archive is read-only when triggered via keyboard or menu

#### Scenario: Virtual .zip panes reject all drop destinations while allowing Copy-only in-app drags out
- **WHEN** the user drags files from the opposite pane or macOS Finder over a `.zip` pane, OR drags one or more real entries out of a `.zip` pane toward a local or remote SSH target
- **THEN** `.zip` panes refuse every drop target cleanly (never mutating the archive), whereas dragging real entries out of a `.zip` pane initiates a Copy-only in-app drag (ignoring `⌘` Move override and never handing off to external macOS `drag_out`)

#### Scenario: Local-only macOS actions, bookmarks, and startup restoration exclude .zip interior locations
- **WHEN** a pane is inside a `.zip` archive and the user invokes `⌘D` (Toggle Bookmark), `⌃⌘T` (`Open in <Terminal>`), `⌥⌘R` (`Reveal in Finder`), or `⌃⌘S` (`Calculate Folder Size`), OR when the application saves state and relaunches
- **THEN** those local-only actions are cleanly disabled or refused with concise non-crashing feedback, `⌘D` does not persist `.zip`-interior bookmarks to `state.conf`, and relaunching zeropane restores the pane's last local directory rather than reopening an archive interior

## REMOVED Requirements

### Requirement: Phase 1 read-only safety guards inside virtual .zip panes
**Reason**: Superseded by `Read-only archive mutation guards inside virtual .zip panes` now that Change 2 enables Copy-only selective extraction (`F5`, in-app drag-and-drop out of `.zip`, and `⌘C` → `⌘V`) while keeping all archive mutations and drop-in destinations strictly refused.
**Migration**: Move and archive-mutating operations remain guarded under `Read-only archive mutation guards inside virtual .zip panes`; Copy-only extraction is governed by `Copy-only selective extraction from virtual .zip panes`.
