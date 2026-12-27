# Spec Delta

## MODIFIED Requirements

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
