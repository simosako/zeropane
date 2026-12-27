# zip-virtual-browsing Specification

## Purpose

Defines read-only Midnight Commander-style virtual directory browsing inside local `.zip` archives, safe bounded Central Directory indexing and caching, virtual navigation lifecycle, archive-change invalidation, and Phase 1 read-only safety guards in zeropane.

## ADDED Requirements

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

### Requirement: Phase 1 read-only safety guards inside virtual .zip panes
While a pane is browsing inside a `.zip` archive in Phase 1, all mutating file operations, drop destinations, local-only macOS integrations, bookmarks, and startup persistence SHALL remain safely disabled or refused with concise feedback while preserving local and remote SSH workflows unchanged.

#### Scenario: Mutating shortcuts and file operations are refused inside .zip panes
- **WHEN** the active pane is inside a `.zip` archive and the user invokes `F2` (Rename), `F5` (Copy to Opposite Pane — deferred to Change 2), `F6` (Move), `F7` / `⇧⌘N` (New Folder), `F8` / `⌘⌫` (Trash/Delete), `⌘C` / `⌘V` / `⌥⌘V` (Clipboard file transfer), `Compress`, or `Extract`
- **THEN** no archive or filesystem mutation occurs, the archive remains untouched on disk, and a concise status notice explains that the archive pane is read-only (or that selective extraction is not yet enabled) when triggered via keyboard or menu

#### Scenario: Virtual .zip panes reject in-app and external drag-and-drop targets and drag initiation
- **WHEN** the user drags files from the opposite pane or macOS Finder over a `.zip` pane, or attempts to drag entries out of a `.zip` pane in Phase 1
- **THEN** `.zip` panes refuse all drop targets cleanly (never mutating the archive) and Phase 1 does not initiate file transfers from `.zip` rows

#### Scenario: Local-only macOS actions, bookmarks, and startup restoration exclude .zip interior locations
- **WHEN** a pane is inside a `.zip` archive and the user invokes `⌘D` (Toggle Bookmark), `⌃⌘T` (`Open in <Terminal>`), `⌥⌘R` (`Reveal in Finder`), or `⌃⌘S` (`Calculate Folder Size`), OR when the application saves state and relaunches
- **THEN** those local-only actions are cleanly disabled or refused with concise non-crashing feedback, `⌘D` does not persist `.zip`-interior bookmarks to `state.conf`, and relaunching zeropane restores the pane's last local directory rather than reopening an archive interior
