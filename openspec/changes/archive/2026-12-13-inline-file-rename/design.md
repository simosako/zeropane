# Design

## Context

`src/ops.rs` already implements non-blocking file transfers (`TransferKind`, `OpOutcome`, `execute_transfer`, `split_name_for_duplicate`) and macOS Trash deletion (`trash_entry`). `src/app.rs` coordinates single-active-op busy guarding (`active_op`), off-thread `rune::task::spawn`, in-place pane refresh (`refresh_pane`), and inline `TextEdit` ownership (`path_jump_edit: TextEdit`). `src/ui.rs` renders directory entries inside `El::virtual_rows_key_with` keyed by `virtual_rows_version`.

See `proposal.md` for motivation and `specs/file-operations/spec.md` for behavioral requirements.

## Goals / Non-Goals

**Goals:**
- Provide true in-row inline renaming via `F2` directly inside the active pane's selected virtualized row with zero extra crates and zero idle redraws once closed (`at-rest frames 0`).
- Match macOS Finder's base-name pre-selection (`README.md` → `README`, `MyApp.app` → `MyApp`, `folder` / `.gitignore` → full name).
- Support APFS case-insensitive case-only renames (`readme.md` → `README.md`) safely while rejecting collisions with distinct entries (`(dev, ino)` check).
- Keep affected panes (including an opposite pane browsing inside a renamed directory) and open Quick Look previews cleanly synchronized.

**Non-Goals:**
- Batch / multi-file renaming — deferred until multi-selection is added (`Change 9+`).
- Renaming on bare `Return` (which intentionally opens directories and launches files/apps in zeropane's Midnight Commander workflow).
- Confirmation dialog on extension change — keep rename instant and keyboard-first.

## Decisions

### 1. Pure Validation, Selection Range, and Execution Helpers in `src/ops.rs`
- **Choice**:
  - `pub fn rename_selection_end(name: &str, kind: EntryKind) -> usize`:
    - `EntryKind::Directory` → `name.len()` (full folder name selected, even when containing dots like `v1.2.3`).
    - `EntryKind::AppBundle` → strip `.app` suffix (`name.len() - 4`, matching `is_app_bundle_name`).
    - `EntryKind::File` → if `name` contains a `.` at an index `> 0` (not a leading dotfile-only dot like `.gitignore`), return the byte offset of the last `.`; otherwise return `name.len()`.
  - `pub fn validate_rename_name(raw: &str) -> Result<&str, String>`:
    - Reject empty/whitespace-only (`raw.trim().is_empty()`), `"."`, `".."`, and names containing `'/'` or `'\0'`. Keep leading/trailing spaces only if non-empty? Actually trim only to detect whitespace-only or reject leading/trailing whitespace? Using `let trimmed = raw.trim();` prevents accidental invisible trailing spaces on rename, which is cleaner and safer.
  - `pub fn execute_rename(src: &Path, new_name: &str) -> OpOutcome`:
    - Validate `new_name` via `validate_rename_name`.
    - Inspect `src` via `fs::symlink_metadata(src)`; extract parent directory and current `file_name`.
    - If `new_name == current_name`: return `OpOutcome::NoOp("Name unchanged".to_owned())`.
    - Compute `dst = parent.join(new_name)`.
    - Collision check: if `let Ok(dst_meta) = fs::symlink_metadata(&dst)`:
      - Compare `(src_meta.dev(), src_meta.ino()) == (dst_meta.dev(), dst_meta.ino())` via `std::os::unix::fs::MetadataExt`.
      - If same inode (macOS APFS case-only rename like `readme.md` → `README.md`), proceed with `fs::rename(src, &dst)`.
      - If different inode, return `OpOutcome::Error(format!("\"{new_name}\" already exists"))` without overwriting.
    - Execute `fs::rename(src, &dst)` and return `OpOutcome::Renamed { old_path: src.to_path_buf(), new_path: dst }` (or `OpOutcome::Error` on I/O failure).
- **Rationale**: Pure functions in `src/ops.rs` make every edge case (invalid characters, dotfiles, `.app` bundles, APFS case-only rename, distinct-file collision) deterministically testable with `cargo test ops::`.

### 2. Panic-Free Inline Rename State and Pre-Flight Validation in `AppState`
- **Choice**: Add `pub const RENAME_INPUT_KEY: &str = "inline-rename-input";`, `pub struct RenameMeta { pub side: PaneSide, pub index: usize, pub src_path: PathBuf, pub original_name: String, pub error: Option<String> }`, and fields `pub rename: Option<RenameMeta>` + `pub rename_edit: TextEdit` directly on `AppState`.
  - **Pre-flight validation before spawning worker**: On `submit_rename(tx)`:
    1. Validate `raw` synchronously (`ops::validate_rename_name`). If invalid, set `rename.error = Some(msg)` + `status_notice = Some(msg)`, keep the inline editor open and focused (`tx.focus(RENAME_INPUT_KEY, true)`), and return `false`.
    2. If `new_name == original_name`, close cleanly via `cancel_rename(tx)` as a no-op and return `true`.
    3. Check same-directory collision pre-flight using the same `(dev, ino)` rule when `dst` exists locally so the user immediately sees `"\"<name>\" already exists"` while keeping the inline editor open to adjust the name (never losing what they typed!).
    4. If valid, close the inline editor (`self.rename = None; self.rename_edit = TextEdit::default(); tx.blur();`), set `active_op`, and run `ops::execute_rename(&src_path, &new_name)` off the UI thread (or synchronously in headless unit tests without an `AppHandle`, matching `run_transfer_step`).
  - **Handling `OpOutcome::Renamed { old_path, new_path }`**:
    - For each pane (`Left`, `Right`):
      - If `same_directory(&pane.cwd, parent)`: call `refresh_pane(side, Some(new_name), tx)` so the renamed entry stays selected.
      - Else if `path_is_same_or_descendant(&pane.cwd, &old_path)`: rewrite the pane's `cwd` prefix from `old_path` to `new_path` and call `refresh_pane(side, None, tx)`.
    - If `self.preview` was open on `old_path` (checked via `finish_pane_refresh`), `preview_stale` triggers `refresh_preview_for_active(tx)` automatically so Quick Look reloads `new_path`!
  - **Mutual exclusion & cancel triggers**:
    - Starting rename cancels any open `path_jump` and clears `type_ahead`; opening `path_jump`, switching panes, clicking a row, navigating directories, or opening a conflict banner cancels any open `rename`.
    - `start_rename` first calls `sync_active_scroll(tx)` so the edited row is guaranteed visible in the virtualized viewport before calling `tx.focus(RENAME_INPUT_KEY, false)`.
    - Note on `select_all_on_focus`: Do **not** set `.select_all_on_focus(true)` on the inline rename `text_input`, because we explicitly set `edit.anchor = 0; edit.focus = ops::rename_selection_end(&entry.name, entry.kind);` so Finder-style stem selection is preserved on focus!

### 3. Virtualized Row Integration in `src/ui.rs`
- **Choice**:
  - In `virtual_entry_list`, pass `state: &AppState` (in addition to `pane: &PaneState`) and compute:
    ```rust
    let rename_ver = state
        .rename
        .as_ref()
        .filter(|r| r.side == side)
        .map(|r| (r.index, r.error.is_some(), &state.rename_edit));
    let version = (pane.revision, is_active, pane.selected, rename_ver);
    ```
    Because `TextEdit` implements `Hash` (covering text, selection, IME composition, and focus), `virtual_rows_version` changes only while actively editing a rename on that pane and stays completely unchanged (`None`) during normal browsing.
  - Inside `entry_row`, when `is_renaming` is true (`state.rename.as_ref().is_some_and(|r| r.side == side && r.index == index)`):
    - Replace the `text(display_name)` node with a compact single-line dark-styled `text_input(&state.rename_edit, theme::FONT_BODY)` inside a crisp `22.0` pt bordered container (`p.pane_bg` fill, `p.active_accent` or `p.error_border` border), keeping the row icon, size, and modified columns intact!
    - Suppress row `.on_press` double-click activation on the renaming row so clicking inside the text box places the caret cleanly rather than launching the file or cancelling the rename!
    - Bind `.on_edit(|s: &mut AppState| &mut s.rename_edit)`, `.on_input_change(|s: &mut AppState, _| s.clear_rename_error())`, `.on_submit(|s: &mut AppState, tx| { let _ = s.submit_rename(tx); })`, and `.on_input_key` for `Key::Escape` → `cancel_rename(tx)`.
- **Rationale**: Keeps the exact 28 pt `ROW_HEIGHT` required by `El::virtual_rows`, prevents double-click accidents while editing text, and preserves `at-rest frames 0` when closed.

## Risks / Trade-offs

- **[`TextEdit` focus + explicit stem selection]** → Setting `edit.anchor = 0; edit.focus = stem_end` without `.select_all_on_focus(true)` keeps the stem selected while leaving the extension unselected; we will verify this explicitly in headless `Runtime` UI tests.
- **[Virtual row height must remain strictly `ROW_HEIGHT` (28 pt)]** → The inline input box uses `h(22.0)` inside the `28.0` pt row with `center_y()`, guaranteeing zero vertical layout shift or clipping.
- **[Clicking the renaming row's own text box vs clicking another row]** → Removing `.on_press(click_row)` only on the actively renaming row allows caret placement and drag selection inside the input, while clicking any other row (or the opposite pane) immediately cancels rename cleanly.
