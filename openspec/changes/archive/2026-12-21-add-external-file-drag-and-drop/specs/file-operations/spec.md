## ADDED Requirements

### Requirement: External file drop-in from macOS applications
Users SHALL be able to drop one or more files, directories, macOS `.app` bundles, or macOS-staged file promises and image drops from Finder or other macOS applications onto either pane's listing area, any regular directory row, or the synthetic `..` parent row in zeropane, executing the transfer off the UI thread as a Copy operation while activating the destination pane and handling destination conflicts safely.

#### Scenario: Dropping external files onto either pane listing area copies them and activates that pane
- **WHEN** the user drags one or more files, directories, or `.app` bundles from Finder or another macOS application and drops them onto the left or right pane's empty background, regular file row, or `.app` bundle row while that pane is displaying a readable directory
- **THEN** that pane becomes the active pane, the dropped items are copied into that pane's current directory off the UI thread without removing the originals, affected panes refresh upon completion, and the status bar confirms completion

#### Scenario: Dropping external files onto a regular directory row or parent row copies them into that folder
- **WHEN** the user drops external files onto a regular directory row (`EntryKind::Directory`) or the synthetic `..` parent row in either pane
- **THEN** that pane becomes the active pane, the dropped items are copied into that hovered subdirectory or parent directory off the UI thread, affected panes refresh, and the status bar confirms completion

#### Scenario: Dropping macOS-staged file promises or image drops copies the materialized files
- **WHEN** the user drags a file promise or image payload from a macOS application (such as Screenshot thumbnails, Photos, or a browser) and drops it onto a valid pane or folder target in zeropane
- **THEN** the materialized file path(s) delivered by macOS are copied into the destination directory off the UI thread with the same refresh and status feedback as standard file drops

#### Scenario: Dropping external files into their own parent directory opens safe conflict resolution
- **WHEN** the user drops an external file from Finder onto a zeropane pane or folder whose destination directory is the file's own parent directory
- **THEN** the inline conflict banner opens offering Keep Both and Cancel (with Overwrite disabled to prevent self-overwrite), and choosing Keep Both creates a unique macOS-style sibling copy off the UI thread without modifying the original

#### Scenario: Multi-item external drop uses batch conflict resolution and consolidated status summary
- **WHEN** the user drops 2 or more external entries onto a valid destination directory and one or more names collide
- **THEN** the transfer runs through the batch transfer queue, prompts with batch conflict controls (`Keep Both`, `Overwrite` when allowed, `Skip`, `Apply to All`, `Cancel`), refreshes affected panes and open Quick Look previews, and reports a consolidated status summary

### Requirement: External drop-in target guards, hover feedback, and status reporting
During an external macOS file drag hovering over zeropane, the application SHALL highlight at most one valid drop target at a time, report the target copy summary in the status bar, reject unsafe or blocked targets without blocking filesystem I/O on the UI thread, and clear all drag feedback cleanly when the drag leaves or finishes.

#### Scenario: Hovering over valid external targets highlights exclusively and updates the status bar
- **WHEN** an external macOS file drag hovers over a valid regular directory row or `..` row inside a pane (versus hovering over a pane's empty background or a non-folder row)
- **THEN** only that hovered row highlights as the drop target without simultaneously highlighting the enclosing pane border (or only the pane highlights when hovering empty space / non-folder rows), and the status bar displays the Copy action, item count, destination directory, and cancel hint

#### Scenario: Application bundles are not treated as drop-target folders for external drops
- **WHEN** an external macOS file drag hovers over or drops onto a `.app` bundle row in a readable pane
- **THEN** the `.app` row does not highlight as a folder drop target and the drop falls through to the enclosing pane's current directory

#### Scenario: Dropping an external directory onto itself or its descendant is refused
- **WHEN** an external drag contains a directory path and hovers over or drops onto that same directory row or a destination directory inside that directory
- **THEN** the target is rejected with no drop highlight and releasing performs no filesystem mutation

#### Scenario: Quick Look preview panes, error panes, and active modal or mutating workflows reject external drops
- **WHEN** a pane is showing a Quick Look preview or an unreadable error state, or when a background transfer, inline conflict banner, Bookmarks popover, or inline rename / new-folder / path-jump editor is active
- **THEN** external drops over affected or guarded targets are rejected with no drop highlight and no filesystem mutation occurs

#### Scenario: External drag leaving the window or completing clears feedback with zero idle redraws
- **WHEN** an external drag exits the zeropane window, is cancelled, or completes its drop
- **THEN** all drop highlights and external drag status feedback clear immediately and settled windows produce zero background polling or idle redraws

### Requirement: Seamless external drag-out handoff to macOS applications
Users SHALL be able to drag a single entry or active multi-selection from either pane out of the zeropane window to Finder, Desktop, or other macOS applications via seamless handoff from an in-app drag to a native macOS drag session, offering Copy consistently with external drop-in without allowing re-drop back into zeropane after handoff.

#### Scenario: Leaving the window hands off single or multi-selected entries to a native macOS drag session
- **WHEN** the user initiates a drag from a single real entry (or from a row belonging to an active multi-selection) in either pane and moves the pointer outside the zeropane window
- **THEN** the in-app drag hands off cleanly to a native macOS drag session carrying all dragged file, directory, or `.app` bundle paths in display order, clears in-app drop highlights and the floating in-app preview pill, and keeps the dragged source rows dimmed in zeropane until the OS drag session finishes

#### Scenario: Dragging out offers Copy only so external transfers stay symmetric with drop-in
- **WHEN** the user drags entries out of zeropane onto macOS Finder, Desktop, or another macOS application
- **THEN** the drag session advertises Copy only (without Move) so Finder displays the Copy (`+`) cursor and copies the entries non-destructively while keeping source files intact in zeropane

#### Scenario: Handed-off external drag does not re-drop back into zeropane
- **WHEN** a drag started in zeropane has handed off to a native macOS drag session after leaving the window and the user moves back over the zeropane window and releases
- **THEN** zeropane does not accept its own handed-off OS drag as an external drop, no duplicate transfer runs, and the drag cancels cleanly

#### Scenario: External Copy completion clears dimming and multi-selection without mutating sources
- **WHEN** a native macOS drag-out session finishes with a Copy (or Link) outcome
- **THEN** zeropane clears source dimming and source multi-selection, leaves the source files untouched, and displays a concise completion notice in the status bar

#### Scenario: Defensive refresh if an external target reports a Move outcome
- **WHEN** a native macOS drag-out session finishes with a Move outcome
- **THEN** zeropane clears source dimming and source multi-selection, refreshes affected panes and closes any open Quick Look preview targeting a moved path, and displays a concise status notice without attempting to delete source files itself

#### Scenario: Cancelled external drag-out restores UI state cleanly
- **WHEN** a native macOS drag-out session is cancelled with `Escape` or released over a non-accepting area
- **THEN** source row dimming clears immediately, files remain unchanged, existing row selection is preserved, and settled windows produce zero idle redraws
