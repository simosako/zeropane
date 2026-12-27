# Spec Delta

## ADDED Requirements

### Requirement: Open items in preferred macOS editor
Users SHALL be able to open one or more selected local regular files or regular directories (or a local pane's current directory from its empty-area context menu) in their configured macOS GUI editor via `F4`, `File -> Open in <Editor>` / `Open in Editor…`, or context menus off the UI thread without AppleScript prompts, opening the on-demand `Editor App…` picker on first use when unconfigured and reporting explicit errors when launch fails.

#### Scenario: F4 opens a single selected local file or regular directory in the configured editor
- **WHEN** a macOS editor is configured, a single local regular file or regular directory is selected in the active pane (excluding `..` and macOS `.app` bundles), and the user presses `F4` or selects `Open in <Editor>` from the `File` menu or row context menu
- **THEN** the application launches the configured `.app` bundle off the UI thread via `/usr/bin/open -a <Editor.app> <path>` without shell interpolation or AppleScript and displays a concise confirmation notice in the status bar

#### Scenario: F4 opens multiple selected local files and directories in a single launch while excluding app bundles
- **WHEN** a macOS editor is configured, multiple local entries are selected in the active pane within the batch launch limit, and the user presses `F4` or selects `Open N Items in <Editor>` from the context menu
- **THEN** the application filters out any selected `.app` bundles, passes all remaining regular file and regular directory paths in display order to a single off-thread `/usr/bin/open -a <Editor.app> <paths...>` invocation, and displays a concise confirmation notice (or refuses safely with a concise status notice if zero eligible entries remain or the batch limit is exceeded)

#### Scenario: First-time F4 when unconfigured opens Editor App picker and launches upon selection
- **WHEN** no editor application is configured yet (`editor_app` is unset) and the user invokes `F4`, `File -> Open in Editor…`, or a context-menu `Open in Editor…` action on one or more eligible local targets
- **THEN** the application opens the on-demand `Editor App…` picker popover retaining those pending target path(s), and as soon as the user picks an editor (from the detected catalog or via `Choose Other…`), the application persists the preference, updates menu titles, closes the popover, and immediately launches the pending target(s) in that editor (while pressing `Escape` or clicking outside cancels cleanly without launching)

#### Scenario: Empty pane background context menu opens the pane's current local directory in the editor
- **WHEN** the user right-clicks empty space in a readable local pane and selects `Open in <Editor>` (or `Open in Editor…` when unconfigured)
- **THEN** that pane becomes active and opens its current directory in the configured editor (or opens the `Editor App…` picker with that directory pending if unconfigured), while `F4` pressed on `..` or in an empty folder does not unexpectedly open the parent or current directory

#### Scenario: App bundles, remote SSH panes, virtual .zip panes, and missing editors report clear feedback without silent fallback
- **WHEN** the user invokes `F4` on a `.app` bundle, `..`, a remote SSH pane, or a virtual `.zip` pane, OR when the configured editor `.app` bundle is missing on disk or `/usr/bin/open` fails
- **THEN** the application does not silently fall back to another application or spawn external editor processes during headless runs or automated tests, and displays an explicit non-crashing status notice (directing the user to `zeropane > Editor App…` when the configured app cannot be found)

## MODIFIED Requirements

### Requirement: Right-click selection semantics and pane context menu
Right-clicking (or macOS Control-clicking) inside either pane SHALL activate that pane, apply Finder-familiar row selection, and present a target-tailored native macOS context menu—including `Open with Default App` on local `.zip` rows, `Open in <Editor>` / `Open in Editor…` on eligible local targets, and `New File` on writable panes while omitting unsupported mutating or local-only actions on remote SSH and read-only `.zip` panes.

#### Scenario: Right-clicking an unselected row selects it and activates its pane
- **WHEN** the user right-clicks (or `⌃+Click`s) an entry row that is not currently part of a multi-selection in either the active or inactive pane
- **THEN** that pane becomes active, any prior multi-selection on that pane clears, selection moves to the clicked row, any unrelated inline editor cancels cleanly, and the single-entry native context menu opens including `Open in <Editor>` (`F4`, or `Open in Editor…` when unconfigured) for regular files and regular directories, `Reveal in Finder` (`⌥⌘R`), and `Copy Path` (`⌥⌘C`) on local panes

#### Scenario: Right-clicking a local .zip file offers virtual Open, Open with Default App, Quick Look, and Extract
- **WHEN** the user right-clicks a local `.zip` regular file row
- **THEN** the single-entry context menu offers `Open` (`Return`, entering the archive as a virtual folder), `Open with Default App` (launching via macOS native `open_path`), `Quick Look` (`Space`), and `Extract` alongside standard local file actions

#### Scenario: Right-clicking a regular directory row offers Open in Terminal
- **WHEN** the user right-clicks a regular directory row in a local pane (excluding macOS `.app` bundles, regular files, the synthetic `..` parent row, and active multi-selections)
- **THEN** the single-entry context menu includes `Open in <Editor>` / `Open in Editor…` (`F4`), `Open in <Terminal>` (displaying the configured terminal application's name, defaulting to `Open in Terminal`), and `Calculate Size` alongside `Reveal in Finder` and `Copy Path`, while regular file rows, `..`, and multi-selection batch menus omit `Open in <Terminal>`

#### Scenario: Right-clicking a macOS application bundle offers Calculate Size
- **WHEN** the user right-clicks a macOS `.app` bundle row in a local pane
- **THEN** the single-entry context menu includes `Calculate Size` while omitting `Open in <Editor>` / `Open in Editor…` and `Open in <Terminal>`, and regular file rows omit `Calculate Size`

#### Scenario: Right-clicking a multi-selected row preserves the multi-selection
- **WHEN** a local pane has 2 or more entries multi-selected and the user right-clicks one of those selected rows
- **THEN** that pane becomes active without clearing the multi-selection and opens the multi-selection batch context menu covering all selected items, including `Open N Items in <Editor>` / `Open N Items in Editor…` (`F4`) whenever at least one selected entry is a regular file or regular directory (omitting it when only `.app` bundles are selected), `Reveal in Finder` (`⌥⌘R`), `Copy N Paths` (`⌥⌘C`), and `Calculate Sizes` whenever at least one selected entry is a directory or `.app` bundle (omitting `Calculate Sizes` when only regular files are selected)

#### Scenario: Right-clicking rows or background in a virtual .zip pane exposes only supported Phase 1 read-only actions
- **WHEN** the user right-clicks a row, multi-selection, `..`, or empty pane background inside a virtual `.zip` pane
- **THEN** the context menu exposes supported read-only and selective-extraction actions (`Open` for virtual directories, `Quick Look`, `Copy to Opposite Pane`, `Copy`, `Copy Path` / `Copy N Paths` / `Copy Folder Path`, `Open Parent Folder` / `Exit Archive`, `Refresh`, `Show Hidden Files`, and `Sort By`) and omits mutating and local-only actions (`Rename`, `New Folder…`, `New File…`, `Move to Opposite Pane`, `Paste`, `Move to Trash`, `Compress`/`Extract`, `Open in <Editor>` / `Open in Editor…`, `Open in <Terminal>`, `Reveal in Finder`/`Open in Finder`, and `Calculate Size`/`Calculate Folder Size`)

#### Scenario: Right-clicking rows or background in a remote SSH pane exposes only supported Phase 1 actions
- **WHEN** the user right-clicks a row, multi-selection, `..`, or empty pane background inside a remote SSH pane
- **THEN** the context menu exposes supported remote actions (`Open` for directories and symlinks, `Quick Look`, `Rename`, `Copy`/`Move to Opposite Pane`, `Copy`/`Paste`, `Copy Path` / `Copy N Paths` / `Copy Folder Path`, `Delete Permanently`, `New Folder…`, `New File…`, `Refresh`, `Show Hidden Files`, `Sort By`, and `Disconnect`) and omits local-only macOS actions (`Compress`/`Extract`, `Open in <Editor>` / `Open in Editor…`, `Open in <Terminal>`, `Reveal in Finder`/`Open in Finder`, and `Calculate Size`/`Calculate Folder Size`)

#### Scenario: Right-clicking the synthetic parent row exposes only safe actions
- **WHEN** the user right-clicks the synthetic `..` parent row
- **THEN** that pane becomes active and opens a minimal context menu offering `Open Parent Folder` (or `Exit Archive` at a `.zip` root), `New Folder…` and `New File…` (writable panes only), and `Refresh`, without exposing rename, copy, move, Trash, Open in Editor, Open in Terminal, Reveal in Finder, Copy Path, or Calculate Size actions

#### Scenario: Right-clicking empty pane background opens pane-level actions
- **WHEN** the user right-clicks empty space below the entry rows (or inside an empty directory) in either local pane
- **THEN** that pane becomes active and opens a native context menu offering `New Folder…`, `New File…` (`⌥⌘N`), `Open in <Editor>` / `Open in Editor…` (enabled when the pane's directory is readable), `Open in <Terminal>` (reflecting the configured terminal application's name with `⌃⌘T` key equivalent, enabled when the pane's directory is readable), `Open in Finder` (enabled when the pane's directory is readable), `Copy Folder Path`, `Calculate Folder Size` (`⌃⌘S`, enabled when the pane's directory is readable), clipboard `Paste` / `Move Items Here` actions, `Refresh`, checkable `Show Hidden Files`, and a `Sort By` submenu (`Name`, `Size`, `Date Modified`, `Ascending`, `Descending`)

#### Scenario: Empty pane background disables Open in Terminal on unreadable panes
- **WHEN** a local pane is in a directory load error state and the user right-clicks its background area
- **THEN** `Open in <Editor>` / `Open in Editor…`, `Open in <Terminal>`, and `Calculate Folder Size` are disabled alongside `New Folder…` and `New File…`

#### Scenario: Empty pane background disables Open in Finder while keeping Copy Folder Path enabled on unreadable panes
- **WHEN** a local pane is in a directory load error state and the user right-clicks its background area
- **THEN** `Open in Finder` is disabled alongside `New Folder…`, `New File…`, `Open in <Editor>` / `Open in Editor…`, `Open in <Terminal>`, and `Calculate Folder Size`, while `Copy Folder Path` remains enabled so the user can copy the directory path string

#### Scenario: Selecting Sort By or Show Hidden Files from the pane context menu updates the pane immediately
- **WHEN** the user selects a sort column or direction from the `Sort By` submenu (or `Show Hidden Files`) in the pane context menu
- **THEN** the target pane updates its sort order in memory without altering the opposite pane (or toggles dotfiles visibility across both panes) and remains at zero idle redraws once settled

#### Scenario: Inline rename preserves native text-field editing menu
- **WHEN** inline filename renaming (`F2`) is active on a row and the user right-clicks inside the rename text input
- **THEN** the row context menu does not intercept the right-click so native text-editing menu actions remain available

### Requirement: Lightweight session, preference, and bookmark persistence
The application SHALL atomically persist user bookmarks (both local paths and `ssh://` remote locations) and lightweight session preferences (last local left/right directories, hidden-files visibility, preview line wrapping, per-pane sort settings, preferred terminal app, preferred editor app, and window dimensions) under `~/Library/Application Support/zeropane/state.conf` with graceful fallback and zero automatic SSH reconnections at startup.

#### Scenario: Saved session, preferences, and bookmarks restore on launch
- **WHEN** the application exits cleanly after saving local and remote `ssh://` bookmarks, hidden-files preference, per-pane sort settings, preferred terminal application, preferred editor application, left/right local directories, and a resized window, and then relaunches normally
- **THEN** the new launch opens with the saved window dimensions, restores both panes' last local directories and independent sort configurations, applies the saved hidden-files visibility, preferred terminal application, and preferred editor application, and restores both local and remote `ssh://` bookmarks in saved order without connecting to any remote bookmark at startup

#### Scenario: Remote SSH pane locations do not trigger automatic connections at startup
- **WHEN** a pane is displaying a remote SSH directory when the application saves state or quits and then relaunches
- **THEN** persisted pane directories retain the last local directory (or fall back to the default local directory) so launching zeropane never initiates blocking or unexpected SSH network connections

#### Scenario: Preferred terminal app persists across launches and defaults to macOS Terminal
- **WHEN** no `terminal_app` entry is present in `state.conf` (or the entry is empty or malformed)
- **THEN** the application defaults to macOS `Terminal.app` without scanning installed applications at startup, and once the user selects a known terminal or custom `.app` bundle, that selection persists in `state.conf` and restores on subsequent launches

#### Scenario: Preferred editor app persists across launches and defaults to unconfigured
- **WHEN** no `editor_app` entry is present in `state.conf` (or the entry is empty or malformed)
- **THEN** the application leaves the editor preference unconfigured without scanning installed applications at startup, and once the user selects a curated editor or custom `.app` bundle, that selection persists under `editor_app=` in `state.conf` (in a format that does not conflict with future CLI editor identifiers) and restores on subsequent launches

#### Scenario: Missing or removed saved directories fall back safely without crashing
- **WHEN** a persisted `left_dir` or `right_dir` no longer exists on disk at startup (or the state file is missing or contains malformed local or `ssh://` bookmark lines)
- **THEN** the application ignores malformed lines without failing startup, falls back any missing pane directory to the default start directory (home directory or `/`), and still restores all valid remaining fields and bookmarks

#### Scenario: Persistence writes atomically and does not touch disk during headless scenes or idle rest
- **WHEN** bookmarks or preferences change, or when the window closes or quits in a normal interactive launch
- **THEN** state is written atomically via a temporary sibling file and rename without partial writes, normal browsing or idle rest performs zero periodic disk writes, and headless scenes/snapshots (`--scene`, `--snap`, `--tree`, `--script`) do not read or modify the user's persisted state file

### Requirement: Automatic macOS FSEvents live directory refresh
The application SHALL watch only the currently displayed local pane directories (and the enclosing local parent directory of any open virtual `.zip` pane) using macOS native FSEvents (non-recursive, event-driven, with no periodic polling timers) and SHALL quietly refresh affected local or virtual `.zip` panes and any open Quick Look preview after brief burst coalescing while deferring disruptive refreshes during active inline editing or internal transfers.

#### Scenario: External file creation, rename, modification, or deletion refreshes affected pane automatically
- **WHEN** an external process creates, modifies, renames, or removes a direct child entry in a local directory currently open in the left or right pane (or in both panes when viewing the same directory)
- **THEN** the affected pane(s) quietly refresh in place off the UI thread after brief event coalescing, preserving cursor proximity, scroll offset, active quick filter, and multi-selection without flashing a loading screen or clobbering transient status notices

#### Scenario: External modification or deletion of an open .zip archive refreshes the virtual .zip pane
- **WHEN** a pane is browsing inside a local `.zip` archive and an external process (or the opposite pane) modifies, replaces, renames, or deletes that `.zip` file on disk
- **THEN** FSEvents on the archive's enclosing local directory triggers a quiet revalidation of the `.zip` pane off the UI thread (reloading updated entries or surfacing a recoverable pane error if the archive was removed) without polling

#### Scenario: Deep nested subdirectory activity and pure read access do not trigger spurious refreshes
- **WHEN** external processes modify files nested deeper than direct children of a watched pane directory (such as inside a subdirectory `target/debug/...`) or only read files without changing them
- **THEN** the watched pane ignores those events and performs zero directory re-reads and zero UI redraws

#### Scenario: Open Quick Look preview updates when external edits affect the active pane
- **WHEN** Quick Look preview mode is open in the opposite pane and an external process modifies or removes the currently previewed file in the active local pane's directory
- **THEN** the active pane refreshes automatically and reloads the open Quick Look preview to reflect the updated content or newly selected entry

#### Scenario: Automatic refreshes defer cleanly during inline editing and internal operations
- **WHEN** an external filesystem event arrives for a pane while inline rename (`F2`), inline new folder (`⇧⌘N` / `F7`), inline new file (`⌥⌘N` / `⇧F4`), inline path jump (`⇧⌘G` / `⌘L`), an active file operation, or a conflict banner is active
- **THEN** the automatic refresh does not disrupt or cancel the user's active input or operation, and any deferred refresh for that pane runs cleanly once the inline editor finishes or cancels

#### Scenario: Navigating panes updates watched directories cleanly and idle usage remains near zero
- **WHEN** either pane navigates to a different local directory, into or out of a virtual `.zip` archive, or to a remote SSH directory (or when the application starts in headless snapshot/scene mode, closes, or quits)
- **THEN** the watcher unregisters any departed local directory (unless still needed by the opposite pane), skips FSEvents registration for remote SSH panes without starting any polling timer, headless scenes start zero watchers, and idle windows remain at zero polling timers and zero redraws

#### Scenario: Manual refresh remains available at all times
- **WHEN** the user presses `⌘R` or `⇧⌘R` regardless of whether live watching is active or whether a pane is local, virtual `.zip`, or remote
- **THEN** manual in-place refresh continues to reload the active pane (or both panes) on demand with explicit status confirmation
