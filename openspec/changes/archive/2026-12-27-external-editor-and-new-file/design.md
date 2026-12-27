# Design

## Context

See `proposal.md` for motivation and scope. zeropane already implements two mature patterns that directly anchor this change:

1. **On-demand macOS external app integration** ([`src/terminal.rs`](../../../src/terminal.rs), [`src/app/external.rs`](../../../src/app/external.rs), [`src/ui/overlays.rs`](../../../src/ui/overlays.rs), [`src/menu.rs`](../../../src/menu.rs), [`src/state_store.rs`](../../../src/state_store.rs)): zero-startup-scan catalog discovery, `Choose Other…` (`NSOpenPanel`), dynamic macOS menu bar synchronization (`sync_native_menus`), off-UI-thread `/usr/bin/open` execution without AppleScript, and headless test capture hooks.
2. **Inline pane creation with Local + SSH execution and bounded Undo/Redo** ([`src/app/navigation.rs`](../../../src/app/navigation.rs), [`src/ui/pane.rs`](../../../src/ui/pane.rs), [`src/ops.rs`](../../../src/ops.rs), [`src/remote_ops.rs`](../../../src/remote_ops.rs)): an inline bar below the active pane header (`new_folder_bar`), validation via `ops::validate_entry_name`, off-thread Local and SFTP execution, dotfile hidden-state notifications, and non-destructive `UndoEntry` safety guards.

All code remains strictly macOS-only, `#![deny(unsafe_code)]`, zero new third-party dependencies, zero startup scanning, and zero idle redraws or polling timers.

## Goals / Non-Goals

**Goals:**
- Provide fast, predictable `F4` external editing for local files and regular directories with a clean first-use picker flow when unconfigured.
- Keep startup cost and idle resource usage at zero by scanning installed editors strictly on demand when the `Editor App…` popover opens.
- Provide inline 0-byte file creation (`⌥⌘N` / `⇧F4`) across Local and Remote SSH panes that pairs naturally with `F4` (`New File` → auto-select → `F4`).
- Keep Undo/Redo non-destructive for newly created local files so edited content can never be lost to `⌘Z`.

**Non-Goals:**
- Terminal-based CLI editors (Neovim, Vim, Helix, nano) launched inside a terminal emulator — explicitly deferred to a future change; this design only ensures `state.conf` tokens remain forward-compatible.
- A combined "Create and immediately open in editor" shortcut (`⇧Return`) inside the `New File` bar — creation and opening stay clean, distinct steps.
- Downloading remote SSH or `.zip` files to local temporary files for external editing and re-uploading on save — external editing is strictly local-only.

## Decisions

### 1. Dedicated `src/editor.rs` mirroring `src/terminal.rs`

Create `src/editor.rs` with:
- `KnownEditor` enum (10 curated macOS GUI editors in picker display order):
  - `VsCode` (`"vscode"`, `"Visual Studio Code"`, `"Visual Studio Code.app"`)
  - `Cursor` (`"cursor"`, `"Cursor"`, `"Cursor.app"`)
  - `Zed` (`"zed"`, `"Zed"`, `"Zed.app"`)
  - `SublimeText` (`"sublime-text"`, `"Sublime Text"`, `"Sublime Text.app"`)
  - `BBEdit` (`"bbedit"`, `"BBEdit"`, `"BBEdit.app"`)
  - `CotEditor` (`"coteditor"`, `"CotEditor"`, `"CotEditor.app"`)
  - `Nova` (`"nova"`, `"Nova"`, `"Nova.app"`)
  - `Xcode` (`"xcode"`, `"Xcode"`, `"Xcode.app"`)
  - `Windsurf` (`"windsurf"`, `"Windsurf"`, `"Windsurf.app"`)
  - `TextEdit` (`"textedit"`, `"TextEdit"`, `"TextEdit.app"`)
- `EditorPreference`: `Known(KnownEditor)` | `Custom(PathBuf)`. Stored on `AppState` and `PersistedState` as `Option<EditorPreference>` defaulting to `None`.
- Search roots: `/Applications` and `~/Applications` for all editors, plus `/System/Applications` (and `/Applications`) for `TextEdit.app`. Resolution uses direct `Path::is_dir()` `stat` probes (no recursive directory traversal).
- Launch invocation: `/usr/bin/open -a <Editor.app> <path1> [<path2> ...]` built with raw `OsString` arguments off the UI thread (zero shell interpolation, zero AppleScript).
- Batch safety cap: `pub const MAX_EDITOR_OPEN_BATCH: usize = 100;` matching `MAX_REVEAL_BATCH` in `src/finder.rs` to prevent accidental `⌘A` + `F4` launches from overwhelming the target editor or hitting `ARG_MAX`.

*Alternative considered*: Defaulting to `TextEdit` like `Terminal` defaults to `Terminal.app`. Rejected because opening source/config files in `TextEdit` on first `F4` is rarely desired by users; defaulting to `None` and opening the picker on first use gives a much cleaner out-of-the-box experience while keeping `TextEdit` available in the catalog.

### 2. Pending-launch continuation inside `EditorPickerState`

```text
  zeropane > Editor App...  -->  EditorPickerState { pending_launch: None }
                                    |-> Pick editor --> save state.conf + "Editor set to <Name>"

  F4 / Open in Editor...    -->  if editor_app == Some(pref) --> launch off UI thread
  (on eligible local paths) -->  if editor_app == None       --> EditorPickerState {
                                                                   pending_launch: Some(paths)
                                                                 }
                                    |-> Pick editor (list or Choose Other...)
                                    |     --> save state.conf + immediately launch(paths)
                                    |-> Esc / backdrop --> discard pending_launch cleanly
```

- Opening `Editor App…` closes conflicting transient UI (Bookmarks, Connect to Server, Terminal App picker, inline editors) and scans installed editors off the UI thread with a monotonic `editor_scan_gen` generation guard (mirroring `terminal_scan_gen`).
- If `Choose Other…` (`NSOpenPanel`) is invoked while `pending_launch` is set, the picker stays logically linked until the dialog resolves: a valid `.app` selection saves the preference, normalizes curated bundles back to `KnownEditor`, closes the picker, and immediately dispatches the pending launch; cancelling the dialog leaves the picker open without mutating state.
- Headless/test runs without an `app_handle` populate deterministic picker options and record launches in `#[cfg(test)] pub last_editor_launch: Option<(EditorPreference, Vec<PathBuf>)>` without touching host `/Applications` or spawning `/usr/bin/open`.

### 3. Forward-compatible `state.conf` persistence (`editor_app=`)

- Add `pub editor_app: Option<EditorPreference>` to `PersistedState` (default `None`).
- Serialize `editor_app=<token>` only when `Some(...)`:
  - `Known(kind)` writes its lowercase catalog ID (e.g., `vscode`, `zed`).
  - `Custom(path)` writes the escaped absolute `.app` bundle path.
- Parse `editor_app=` via `EditorPreference::from_config_value`: unknown or malformed tokens fall back safely to `None`.
- Keeping known IDs as plain identifiers without prefixes reserves namespaces such as `cli:nvim` for future terminal-editor support without breaking existing `state.conf` files.

### 4. Target eligibility, menus, and shortcut routing

- **Eligible targets for `F4` / `File -> Open in <Editor>`**:
  - Active pane must be `Location::Local` and not in `PaneLoadState::Error`.
  - Collect `action_target_entries()` (selected multi-selection or focused cursor entry, excluding `..`).
  - Filter to `EntryKind::File | EntryKind::Directory` (excluding `EntryKind::AppBundle`).
  - If pane is remote SSH or `.zip`, show `"Open in Editor is only available for local files and folders"`.
  - If no real entry is selected (e.g., `..` or empty folder), show `"Select a file or folder to open in editor"` (preventing accidental launches on `..`).
  - If all selected items are `.app` bundles, show `"Cannot open .app bundles in editor"`.
  - If eligible count exceeds `MAX_EDITOR_OPEN_BATCH`, refuse with `"Too many items selected to open in editor (max 100)"`.
- **Pane background context menu**:
  - Local pane background adds `New File…` (`⌥⌘N`) below `New Folder…` and `Open in <Editor>` / `Open in Editor…` (targeting the pane's current directory, disabled when `PaneLoadState::Error`) above `Open in <Terminal>`.
  - Remote SSH pane background adds `New File…` (`⌥⌘N`) below `New Folder…` (omitting `Open in Editor`).
  - Virtual `.zip` pane context menus omit both `New File…` and `Open in Editor`.
  - Parent row (`..`) context menu adds `New File…` alongside `New Folder…` on writable (local and remote) panes.
- **Native macOS menus (`src/menu.rs`)**:
  - Update `build_native_menu_items` / `sync_native_menus` to accept `&Option<EditorPreference>` alongside `&TerminalPreference`.
  - `zeropane` menu: `Editor App…` (`app-editor-picker`) below `Terminal App…`.
  - `File` menu: `New File` (`file-new-file`, `alt+cmd+n`, `keys_first`) below `New Folder`; dynamic `Open in <Editor>` / `Open in Editor…` (`file-open-in-editor`, `f4`, `keys_first`) above `Open in <Terminal>`.
- **Keyboard routing (`src/app/input.rs`)**:
  - `Key::Function(4)` with no modifiers triggers `open_active_selection_in_editor(tx)`.
  - `Key::Function(4)` with `shift_only` triggers `start_new_file(tx)`.
  - `cmd_alt_only` + `'n'` triggers `start_new_file(tx)`.
  - Modal popovers (`editor_picker`, `terminal_picker`, `bookmarks_popover`, `connect_server`) and banners (`pending_conflict`, `pending_remote_delete`) guard against `F4` / `⇧F4` / `⌥⌘N` leaking through while open, and `tx.text_focused()` yields to inline text inputs.
- **Status bar (`src/ui/mod.rs`)**:
  - Update `STATUS_SHORTCUT_HINTS` to include `[F4] Edit` between `[F2] Rename` and `[F5] Copy`. Leave `REMOTE_STATUS_SHORTCUT_HINTS` and `ZIP_STATUS_SHORTCUT_HINTS` unchanged.

### 5. Inline New Empty File creation (`NewFileMeta` + Local/SSH atomic workers)

- Mirror `new_folder` cleanly with dedicated `new_file: Option<NewFileMeta>` and `new_file_edit: TextEdit` plus `NEW_FILE_INPUT_KEY = "new-file-input"` (keeping existing `new_folder` state and tests untouched while enforcing mutual exclusion in `dismiss_transient_ui`, `start_new_folder`, `start_new_file`, `click_row`, FSEvents deferral `has_active_inline_edit()`, and drag suppression).
- `new_file_bar` in `src/ui/pane.rs` renders directly beneath the active pane header (identical geometry and dark border styling to `new_folder_bar`), displaying a file icon, empty focused `TextEdit` with placeholder `"New file name (e.g. notes.md)"`, and `[Return] Create  [Esc] Cancel` hints (or inline error text).
- Pre-flight validation in `submit_new_file`:
  - `ops::validate_entry_name(&text)` (rejects empty/whitespace, `.`, `..`, `/`, NUL).
  - Collision check: `ops::entry_name_exists(local_dir, &trimmed)` using `symlink_metadata` locally (catching dangling symlinks as well as regular files/dirs), or `remote_ops::remote_name_exists_in_listing(&entries, &trimmed)` on SSH.
- Off-UI-thread creation:
  - **Local (`ops::execute_create_file`)**: validates name, checks `symlink_metadata` for clean collision reporting, and opens with `OpenOptions::new().write(true).create_new(true).open(&target)` (`O_CREAT | O_EXCL`), returning `OpOutcome::CreatedFile { path: Location::Local(target) }`.
  - **Remote SSH (`remote_ops::execute_remote_create_file`)**: validates name, runs `backend.lstat(&target)` pre-check, then calls existing `backend.upload_reader(&mut io::empty(), &target, SftpAttrs { permissions: Some(0o644), .. }, /* exclusive */ true, &|| false, &mut |_| {})`, returning `OpOutcome::CreatedFile { path: Location::Ssh(target) }`. Zero new SFTP protocol methods required.
- Completion handling (`OpOutcome::CreatedFile { path }`):
  - Refreshes all panes displaying `path.parent()` with the newly created file selected and scrolled into view.
  - Pushes `UndoEntry::CreateFile { path: local_path }` for local files only (SSH remains excluded from local undo history).
  - If `file_name.starts_with('.') && !self.show_hidden`, sets status notice `"Created \"{file_name}\" (hidden — press ⇧⌘. to show)"`; otherwise `"Created file \"{file_name}\""`.

### 6. Non-destructive Undo/Redo for `UndoEntry::CreateFile`

Extend `UndoEntry` in `src/ops.rs` with `CreateFile { path: PathBuf }`:
- `menu_title`: `"{verb} New File \"{name}\""` (truncated to `MAX_MENU_ENTRY_NAME_CHARS`).
- **Undo (`execute_undo_create_file`)**:
  - Call `fs::symlink_metadata(&path)`:
    - `Err(NotFound)` → `HistoryFailure::Unrecoverable` (drop stale entry so earlier history remains reachable).
    - `Ok(meta)` where `!meta.file_type().is_file()` → `HistoryFailure::Retryable` (`Cannot undo: "{name}" is no longer a regular file`).
    - `Ok(meta)` where `meta.len() > 0` → `HistoryFailure::Retryable` (`Cannot undo: "{name}" is not empty`).
    - `Ok(meta)` (0-byte regular file) → `fs::remove_file(&path)` and refresh affected panes.
- **Redo (`execute_redo_create_file`)**:
  - Verify parent directory exists (`Unrecoverable` if missing).
  - Create atomically via `OpenOptions::new().write(true).create_new(true).open(&path)` (`Retryable` collision on `AlreadyExists`), refreshing affected panes and selecting the recreated file.
- Ensure `sync_standard_undo_menu` also treats `self.editor_picker.is_some()` as a modal overlay that disables file Undo/Redo while open, and yields to `TextEdit` undo when `new_file_edit` is focused.

## Risks / Trade-offs

- **[Curated editor bundle name variance]** → Standard macOS `.app` names (e.g., `Visual Studio Code.app`, `Sublime Text.app`, `/System/Applications/TextEdit.app`) cover the common installs, and `Choose Other…` (`NSOpenPanel`) covers Insiders/nightly/custom-located `.app` bundles cleanly.
- **[Large multi-selection passed to external editor]** → Enforcing `MAX_EDITOR_OPEN_BATCH = 100` prevents `⌘A` + `F4` accidents from freezing the external editor or overflowing OS argument limits while supporting normal multi-file editing.
- **[Undo safety after editing a newly created file]** → Checking `symlink_metadata` (`is_file() && len() == 0`) before `remove_file` guarantees `⌘Z` never deletes user-written content, accepting the benign trade-off that a file opened, edited, and saved back to 0 bytes is treated as empty.
- **[Native menu shortcut vs focused inline input]** → Registering `File -> Open in <Editor>` (`F4`) and `File -> New File` (`⌥⌘N`) with `.keys_first()` ensures Rune routes keystrokes to focused text inputs and modal overlays before invoking global menu actions.
