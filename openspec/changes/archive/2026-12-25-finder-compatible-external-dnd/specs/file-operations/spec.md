## MODIFIED Requirements

### Requirement: External file drop-in from macOS applications
Users SHALL be able to drop files, directories, `.app` bundles, or macOS-staged promises and images from Finder or other macOS apps onto either pane, a regular directory row, or `..`, resolving Move or Copy by macOS Finder volume and modifier rules (keeping staged promises/images Copy-only) off the UI thread while activating the destination pane.

#### Scenario: Dropping external files onto either pane listing area copies them and activates that pane
- **WHEN** the user drags one or more files, directories, or `.app` bundles from Finder or another macOS application across volumes (or while holding `⌥ Option`) and drops them onto the left or right pane's empty background, regular file row, or `.app` bundle row while that pane is displaying a readable directory
- **THEN** that pane becomes the active pane, the dropped items are copied into that pane's current directory off the UI thread without removing the originals, affected panes refresh upon completion, and the status bar confirms completion

#### Scenario: Dropping external files onto a regular directory row or parent row copies them into that folder
- **WHEN** the user drops external files across volumes (or while holding `⌥ Option`) onto a regular directory row (`EntryKind::Directory`) or the synthetic `..` parent row in either pane
- **THEN** that pane becomes the active pane, the dropped items are copied into that hovered subdirectory or parent directory off the UI thread, affected panes refresh, and the status bar confirms completion

#### Scenario: Dropping external real files onto a same-volume target without modifiers performs Move
- **WHEN** the user drags one or more real files, directories, or `.app` bundles from Finder or another macOS application onto either pane's listing area, a regular directory row, or the synthetic `..` parent row on the same filesystem volume without holding `⌥ Option` or `⌘ Command` (and the drag source permits Move)
- **THEN** that pane becomes the active pane, the dropped items are moved into the target directory off the UI thread, affected panes refresh upon completion, and the status bar confirms the move

#### Scenario: Holding Command forces Move across volumes and Option+Command resolves safely to Copy
- **WHEN** the user holds `⌘ Command` alone while dropping external real files onto a valid target on another volume (when permitted by the drag source), OR holds both `⌥ Option` and `⌘ Command`
- **THEN** `⌘ Command` alone executes a Move off the UI thread and holding both `⌥ Option` and `⌘ Command` resolves safely to Copy

#### Scenario: Dropping macOS-staged file promises or image drops copies the materialized files
- **WHEN** the user drags a file promise or image payload from a macOS application (such as Screenshot thumbnails, Photos, or a browser) and drops it onto a valid pane or folder target in zeropane regardless of volume or modifier keys
- **THEN** the operation always resolves to Copy and the materialized file path(s) delivered by macOS are copied into the destination directory off the UI thread with the same refresh and status feedback as standard file drops

#### Scenario: Dropping external files into their own parent directory opens safe conflict resolution
- **WHEN** the user drops an external file from Finder onto a zeropane pane or folder whose destination directory is the file's own parent directory while resolving to Copy (for example while holding `⌥ Option`)
- **THEN** the inline conflict banner opens offering Keep Both and Cancel (with Overwrite disabled to prevent self-overwrite), and choosing Keep Both creates a unique macOS-style sibling copy off the UI thread without modifying the original

#### Scenario: Dropping external files into their own parent directory as Move is refused
- **WHEN** the user drags an external real file from Finder onto a zeropane pane or folder whose destination directory is the file's own parent directory without holding `⌥ Option` (resolving to Move)
- **THEN** the target is rejected with no drop highlight, native drag feedback indicates refusal, and releasing performs no filesystem mutation

#### Scenario: Multi-item external drop uses batch conflict resolution and consolidated status summary
- **WHEN** the user drops 2 or more external entries onto a valid destination directory and one or more names collide
- **THEN** the transfer runs through the batch transfer queue as the resolved Move or Copy operation, prompts with batch conflict controls (`Keep Both`, `Overwrite` when allowed, `Skip`, `Apply to All`, `Cancel`), refreshes affected panes and open Quick Look previews, and reports a consolidated status summary

### Requirement: External drop-in target guards, hover feedback, and status reporting
During an external macOS file drag hovering over zeropane, the application SHALL highlight at most one valid drop target at a time, synchronize native macOS cursor feedback and status bar Move/Copy summaries live without blocking UI-thread filesystem I/O, reject unsafe or blocked targets, and clear all drag feedback cleanly when the drag leaves or finishes.

#### Scenario: Hovering over valid external targets highlights exclusively and updates the status bar
- **WHEN** an external macOS file drag hovers over a valid regular directory row or `..` row inside a pane (versus hovering over a pane's empty background or a non-folder row), or when the user presses or releases `⌥ Option` or `⌘ Command` mid-hover
- **THEN** only that hovered row highlights as the drop target without simultaneously highlighting the enclosing pane border (or only the pane highlights when hovering empty space / non-folder rows), native macOS drag feedback reflects Move (no `+` badge) or Copy (`+` badge) matching the resolved operation, and the status bar displays the live action (`Move` or `Copy`), item count, destination directory, and modifier/cancel hints

#### Scenario: Source volume probing never blocks the UI thread and fails safe to Copy
- **WHEN** an external macOS file drag enters zeropane from a local or slow network volume
- **THEN** volume identification runs off the UI thread at most once per drag session without stalling hover updates, and until volume equality is confirmed (or if volume metadata is unavailable) the drag resolves safely to Copy rather than Move

#### Scenario: Application bundles are not treated as drop-target folders for external drops
- **WHEN** an external macOS file drag hovers over or drops onto a `.app` bundle row in a readable pane
- **THEN** the `.app` row does not highlight as a folder drop target and the drop falls through to the enclosing pane's current directory

#### Scenario: Dropping an external directory onto itself or its descendant is refused
- **WHEN** an external drag contains a directory path and hovers over or drops onto that same directory row or a destination directory inside that directory
- **THEN** the target is rejected with no drop highlight, native drag feedback indicates refusal, and releasing performs no filesystem mutation

#### Scenario: Quick Look preview panes, error panes, and active modal or mutating workflows reject external drops
- **WHEN** a pane is showing a Quick Look preview or an unreadable error state, or when a background transfer, inline conflict banner, Bookmarks popover, or inline rename / new-folder / path-jump editor is active
- **THEN** external drops over affected or guarded targets are rejected with no drop highlight, native drag feedback indicates refusal, and no filesystem mutation occurs

#### Scenario: External drag leaving the window or completing clears feedback with zero idle redraws
- **WHEN** an external drag exits the zeropane window, is cancelled, or completes its drop
- **THEN** all drop highlights and external drag status feedback clear immediately and settled windows produce zero background polling or idle redraws

## REMOVED Requirements

### Requirement: Seamless external drag-out handoff to macOS applications
**Reason**: Replaced Copy-only external drag-out symmetry with Finder-compatible Copy, Move, and Link drag-out handoff matching the upgraded bidirectional Finder-compatible external drop-in behavior.
**Migration**: Satisfied by `Finder-compatible external drag-out handoff to macOS applications`.

## ADDED Requirements

### Requirement: Finder-compatible external drag-out handoff to macOS applications
Users SHALL be able to drag a single entry or active multi-selection from either pane out of the zeropane window to Finder, Desktop, or other macOS applications via seamless handoff to a native macOS drag session advertising Copy, Move, and Link without allowing re-drop back into zeropane after handoff.

#### Scenario: Leaving the window hands off single or multi-selected entries to a native macOS drag session
- **WHEN** the user initiates a drag from a single real entry (or from a row belonging to an active multi-selection) in either pane and moves the pointer outside the zeropane window
- **THEN** the in-app drag hands off cleanly to a native macOS drag session carrying all dragged file, directory, or `.app` bundle paths in display order, clears in-app drop highlights and the floating in-app preview pill, and keeps the dragged source rows dimmed in zeropane until the OS drag session finishes

#### Scenario: Dragging out advertises Copy, Move, and Link so Finder applies native volume and modifier semantics
- **WHEN** the user drags entries out of zeropane onto macOS Finder, Desktop, or another macOS application
- **THEN** the drag session advertises Copy, Move, and Link operations so Finder defaults to Move (no `+` badge) on the same volume, Copy (`+` badge) across volumes, Copy while holding `⌥ Option`, Move while holding `⌘ Command`, and Alias/Link while holding `⌥⌘`

#### Scenario: Handed-off external drag does not re-drop back into zeropane
- **WHEN** a drag started in zeropane has handed off to a native macOS drag session after leaving the window and the user moves back over the zeropane window and releases
- **THEN** zeropane does not accept its own handed-off OS drag as an external drop, no duplicate transfer runs, and the drag cancels cleanly

#### Scenario: External Copy or Link completion clears dimming and multi-selection without mutating sources
- **WHEN** a native macOS drag-out session finishes with a Copy or Link outcome
- **THEN** zeropane clears source dimming and source multi-selection, leaves the source files untouched, and displays a concise completion notice in the status bar

#### Scenario: External Move completion refreshes affected panes and Quick Look without unlinking in zeropane
- **WHEN** a native macOS drag-out session finishes with a Move outcome (such as a same-volume drop into Finder or Desktop)
- **THEN** zeropane clears source dimming and source multi-selection, refreshes affected panes and closes any open Quick Look preview targeting a moved path, and displays a concise Move completion notice in the status bar without unlinking source files itself

#### Scenario: Cancelled external drag-out restores UI state cleanly
- **WHEN** a native macOS drag-out session is cancelled with `Escape` or released over a non-accepting area
- **THEN** source row dimming clears immediately, files remain unchanged, existing row selection is preserved, and settled windows produce zero idle redraws
