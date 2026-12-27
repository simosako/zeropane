# zip-virtual-browsing Specification

## Purpose

Defines read-only Midnight Commander-style virtual directory browsing inside local `.zip` archives, safe bounded Central Directory indexing and caching, virtual navigation lifecycle, archive-change invalidation, and Phase 1 read-only safety guards in zeropane.

## Requirements

### Requirement: Entering and exiting local .zip archives as read-only virtual directories
Users SHALL be able to enter a valid local `.zip` archive in either pane as a read-only virtual folder (Midnight Commander style), navigate into nested archive subdirectories, and exit back to the enclosing local directory with the `.zip` archive re-selected, while keeping nested `.zip`-inside-`.zip` archives and remote SSH `.zip` archives out of virtual browsing scope.

#### Scenario: Entering a valid local .zip archive opens its virtual root
- **WHEN** a valid local `.zip` regular file is selected in the active pane and the user presses `Return`, double-clicks it, or chooses `Open` from its context menu
- **THEN** the active pane navigates off the UI thread into the archive's virtual root directory without extracting archive payloads to disk, displays the synthetic `..` parent row followed by the archive's top-level directories and files, records the enclosing local directory in pane Back history, and leaves the opposite pane unchanged

#### Scenario: Descending into subdirectories and ascending inside a .zip archive
- **WHEN** a pane is inside a `.zip` archive and the user activates a virtual subdirectory row, or activates `..` / presses `Backspace` / `⌘ArrowUp` from a nested virtual subdirectory
- **THEN** the pane navigates into that virtual subdirectory (or up to its parent virtual directory with the exited subdirectory selected) cleanly without modifying the archive on disk

#### Scenario: Exiting the archive root returns to the enclosing local folder with the .zip selected
- **WHEN** a pane is at the root of a `.zip` archive and the user activates `..`, presses `Backspace` or `⌘ArrowUp`, or selects `Exit Archive`
- **THEN** the pane navigates back to the local directory containing that `.zip` file with the `.zip` file selected and scrolled into view

#### Scenario: Invalid, corrupt, multi-disk, or missing .zip archives refuse cleanly without crashing
- **WHEN** the user attempts to enter a local `.zip` file that is corrupt, truncated, not a valid ZIP archive, an unsupported multi-disk archive, or unreadable
- **THEN** the application does not crash, keeps the active pane on its current directory (or surfaces a recoverable pane error if navigated via history/refresh), and displays a concise error notice explaining why the archive could not be browsed

#### Scenario: Nested .zip inside a .zip and remote SSH .zip files are not entered as virtual folders
- **WHEN** the user presses `Return` or double-clicks a `.zip` entry inside an already-open `.zip` pane, or a `.zip` file inside a remote SSH pane
- **THEN** the application does not open a nested or remote virtual `.zip` session and instead opens opposite-pane Quick Look for that entry

### Requirement: Safe bounded Central Directory indexing and virtual directory tree construction
Virtual `.zip` browsing SHALL inspect only the archive's Central Directory (supporting standard ZIP, ZIP64, and SFX-prefixed archives) under strict memory and entry bounds with zero payload decompression, normalizing archive paths safely against traversal and synthesizing missing intermediate directories.

#### Scenario: Central Directory constructs normalized virtual tree with synthesized directories
- **WHEN** a `.zip` archive contains file entries such as `a/b/file.txt` without explicit `a/` or `a/b/` directory records, or uses `\` path separators or leading `./` / `/` prefixes
- **THEN** the virtual filesystem normalizes separators to `/`, strips leading `./` and `/` prefixes, synthesizes the missing intermediate virtual directories (`a` and `a/b`), preserves standard directories-first sorting, and supports case-insensitive filtering, type-ahead, and multi-selection identically to local panes

#### Scenario: Unsafe traversal and malformed archive paths are safely excluded
- **WHEN** a `.zip` archive contains entries with parent-directory traversal segments (`..`) or embedded NUL bytes
- **THEN** those unsafe entries are excluded from the virtual directory listing so they can never escape archive boundaries or confuse navigation

#### Scenario: Symbolic links and __MACOSX entries inside archives are represented safely
- **WHEN** a `.zip` archive contains Unix symbolic link entries or a `__MACOSX` folder
- **THEN** symbolic links are presented as non-directory file entries without dereferencing or following targets, and `__MACOSX` entries remain browseable like ordinary archive entries

#### Scenario: Encrypted and empty archives remain browseable without prompting for passwords
- **WHEN** the user enters a valid empty `.zip` archive or a `.zip` archive containing encrypted entries
- **THEN** an empty archive opens showing only `..` and an empty-folder state, and an archive with encrypted entries lists its Central Directory structure cleanly without prompting for passwords or attempting decryption

#### Scenario: Huge archives enforce strict Central Directory and entry caps
- **WHEN** a `.zip` archive exceeds the virtual browsing Central Directory byte cap (`16 MiB`) or entry count cap (`100,000` entries)
- **THEN** indexing stops safely within bounds without unbounded memory allocation, marks the pane listing as truncated with a clear notice, and keeps the UI responsive

### Requirement: Bounded in-memory archive index caching and zero-idle lifecycle
The application SHALL cache parsed virtual `.zip` indexes in memory for at most two active archives keyed by archive path, file length, and modification time so subfolder navigation inside an open archive requires zero redundant disk reads, and SHALL evict unused caches promptly on exit, standby, or quit.

#### Scenario: Subfolder navigation within an open .zip archive reuses the cached index
- **WHEN** a pane enters a `.zip` archive and navigates between subdirectories inside that same archive while the archive file on disk is unchanged
- **THEN** virtual directory listings are served from the bounded in-memory index without re-reading the archive's Central Directory from disk

#### Scenario: Leaving an archive, standby, or quit evicts unused archive index caches
- **WHEN** neither pane references a `.zip` archive anymore (including after navigating out or switching panes, while preserving the cache if shadowed behind opposite-pane Quick Look), or when the window enters standby (`⌘W`) or quits (`⌘Q`)
- **THEN** unreferenced archive indexes are dropped promptly from memory and idle windows remain at zero polling timers and zero redraws

#### Scenario: External archive modification or deletion invalidates the cached index safely
- **WHEN** an open `.zip` file on disk is modified, replaced, renamed, or deleted externally (or modified from the opposite pane) and the pane refreshes via FSEvents or manual `⌘R` / `⇧⌘R`
- **THEN** a changed archive re-parses its Central Directory off the UI thread (updating entries or clamping cleanly if the current virtual subdirectory no longer exists), and a deleted or unreadable archive clears its stale cache and surfaces a recoverable pane error allowing the user to ascend back to the parent local directory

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
- **WHEN** the active pane is inside a `.zip` archive and the user invokes `F2` (Rename), `F6` (Move), `F7` / `⇧⌘N` (New Folder), `⌥⌘N` / `⇧F4` (New File), `F8` / `⌘⌫` (Trash/Delete), `⌘V` / `⌥⌘V` (Paste into the `.zip` pane), `Compress`, or `Extract`
- **THEN** no archive or filesystem mutation occurs, the archive remains untouched on disk, and a concise status notice explains that the archive is read-only when triggered via keyboard or menu

#### Scenario: Virtual .zip panes reject all drop destinations while allowing Copy-only in-app drags out
- **WHEN** the user drags files from the opposite pane or macOS Finder over a `.zip` pane, OR drags one or more real entries out of a `.zip` pane toward a local or remote SSH target
- **THEN** `.zip` panes refuse every drop target cleanly (never mutating the archive), whereas dragging real entries out of a `.zip` pane initiates a Copy-only in-app drag (ignoring `⌘` Move override and never handing off to external macOS `drag_out`)

#### Scenario: Local-only macOS actions, bookmarks, and startup restoration exclude .zip interior locations
- **WHEN** a pane is inside a `.zip` archive and the user invokes `⌘D` (Toggle Bookmark), `F4` (`Open in <Editor>` / `Open in Editor…`), `⌃⌘T` (`Open in <Terminal>`), `⌥⌘R` (`Reveal in Finder`), or `⌃⌘S` (`Calculate Folder Size`), OR when the application saves state and relaunches
- **THEN** those local-only actions are cleanly disabled or refused with concise non-crashing feedback, `⌘D` does not persist `.zip`-interior bookmarks to `state.conf`, and relaunching zeropane restores the pane's last local directory rather than reopening an archive interior
