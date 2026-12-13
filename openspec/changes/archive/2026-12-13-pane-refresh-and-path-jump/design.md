# Design

## Context

`AppState::refresh_pane` and `AppState::finish_pane_refresh` in `src/app.rs` already support flicker-free off-thread in-place directory reloads (`PaneState::begin_refresh`) used after file copy/move/trash operations. `top_bar` in `src/ui.rs` currently renders a static breadcrumb (`{title} — {display_path}`) and an active-pane badge, and `AppState::on_key_capture` already begins with `if tx.text_focused() { return false; }` so Rune's native text fields receive keystrokes cleanly without colliding with pane shortcuts or type-ahead selection.

See `proposal.md` for motivation and `specs/directory-browsing/spec.md` for behavioral requirements.

## Goals / Non-Goals

**Goals:**
- Expose on-demand manual refresh via `⌘R` (active pane) and `⇧⌘R` (both panes), reusing the existing non-blocking `begin_refresh` pipeline and forcing Quick Look content refresh when Quick Look is open.
- Provide a clean, dark-themed inline top-bar path editor triggered by `⇧⌘G` / `⌘L` using Rune's built-in `text_input` + `TextEdit` with zero new dependencies and zero idle redraws when closed (`at-rest frames 0`).
- Handle absolute paths, `~` / `~/...` expansion, relative paths, `.` / `..` normalization, file/app-bundle parent selection, and non-destructive validation errors cleanly.

**Non-Goals:**
- Tab path autocomplete dropdown or history popup in the path editor — deferred to a later change to keep scope focused and lightweight.
- Background FSEvents directory watching — deferred to a later change (`Change 9+`).
- Interactive inline file renaming (`F2`) — tracked separately as Change 6.

## Decisions

### 1. Manual Refresh Reuses `refresh_pane` with Selected-Name Preservation and Quick Look Reload
- **Choice**: Add `AppState::refresh_active_pane(&mut self, tx: &mut Tx)` (`⌘R`) and `AppState::refresh_both_panes(&mut self, tx: &mut Tx)` (`⇧⌘R`).
  - Capture the pane's currently selected entry name (when not `..`) and pass it to `refresh_pane(side, selected_name, tx)` so the cursor stays on the same file even if newly added/removed files shift its row index; if the file disappeared, `begin_refresh`'s `fallback_index` clamps cleanly to the nearest surviving row.
  - Track a boolean `force_preview_refresh` flag (or pass a `reload_preview: bool` parameter into `refresh_pane` / `finish_pane_refresh`) so manual refresh also re-reads an open Quick Look preview even when the selected path did not change (for example, when an external editor modified the previewed file on disk).
  - Clear any active type-ahead buffer and set a concise `status_notice` (`"Refreshed"` or `"Refreshed both panes"`).
- **Rationale**: Zero duplicated directory-loading code, zero loading flash, and keeps idle CPU strictly at 0.
- **Alternatives considered**: Calling `navigate_pane` (flashes `PaneLoadState::Loading` and resets scroll to `0.0`, losing the user's reading position).

### 2. Pure Path Resolution Helper in `src/fs.rs`
- **Choice**: Add `pub enum JumpTarget { Directory(PathBuf), SelectInParent { dir: PathBuf, entry_name: String } }` and `pub fn resolve_jump_path(raw: &str, cwd: &Path, home_dir: Option<&Path>) -> Result<JumpTarget, String>` in `src/fs.rs`.
  - Trim surrounding whitespace; reject empty input with `"Enter a path"`.
  - Expand `~` (exact `"~"`) and `~/...` using `home_dir` (returning a clear error if home is unavailable).
  - Join relative paths onto `cwd`, lexically normalize `.` and `..` segments (handling root `/` safely without panicking), and inspect `std::fs::metadata` (following symlinks so symlinked directories such as `/tmp` -> `/private/tmp` or symlinked folders open cleanly):
    - If `.app` bundle (directory whose extension is `.app`, matching `fs::classify_entry`): return `JumpTarget::SelectInParent { dir: parent, entry_name }` so the user lands on the `.app` bundle in its parent folder rather than descending into `Contents/`.
    - Else if `meta.is_dir()`: return `JumpTarget::Directory(resolved)`.
    - Else (regular file): return `JumpTarget::SelectInParent { dir: parent, entry_name }`.
    - If `metadata` fails: return a concise human-readable error (`"Path not found: ..."` or OS error).
- **Rationale**: Keeps filesystem path resolution pure, deterministic, and directly unit-testable in `src/fs.rs`.

### 3. Inline Top-Bar Path Editor (`PathJumpState`) Using Rune `text_input`
- **Choice**: Store `pub path_jump: Option<PathJumpState>` on `AppState`, where `PathJumpState` holds `pub edit: TextEdit`, `pub target_pane: PaneSide`, and `pub error: Option<String>`.
  - Trigger: `⇧⌘G` (`cmd && shift && !ctrl && !alt`, letter `'g'`) and `⌘L` (`cmd && !shift && !ctrl && !alt`, letter `'l'`) in `AppState::on_key_capture` (when `pending_conflict` is `None`).
  - Opening initializes `TextEdit::new(initial_path)` with the active pane's display path (`display_path(active)`, e.g. `~/Projects/zeropane` or `/Users/...`), sets `path_jump = Some(...)`, clears type-ahead, and calls `tx.focus(PATH_JUMP_INPUT_KEY, true)`.
  - In `src/ui.rs`: when `state.path_jump` is `Some(jump)`, `top_bar` renders a dark bordered single-line `text_input(&jump.edit, theme::FONT_LABEL).key(PATH_JUMP_INPUT_KEY).single_line().select_all_on_focus(true)` with:
    - `.on_edit(|s: &mut AppState| ...)` (using a safe field accessor or keeping `edit: TextEdit` directly accessible on `AppState` alongside `path_jump_active` — see note below!)
    - `.on_input_change(|s: &mut AppState, _| s.clear_path_jump_error())`
    - `.on_submit(|s: &mut AppState, tx| s.submit_path_jump(tx))`
    - `.on_input_key(|s: &mut AppState, ev, tx| ...)` handling `Key::Escape` to call `s.cancel_path_jump(tx)`.
  - **Borrow-safety detail for `on_edit`**: Rune's `.on_edit(|s: &mut AppState| -> &mut TextEdit)` requires returning `&mut TextEdit` directly from `AppState` (not `Option<&mut TextEdit>`). Storing `pub path_jump_edit: TextEdit` as a direct field on `AppState` (cleared when closed) alongside `pub path_jump: Option<PathJumpMeta>` (`target_pane`, `error`) satisfies `.on_edit(|s: &mut AppState| &mut s.path_jump_edit)` cleanly with zero `.unwrap()` or `expect()` (`#![forbid(unsafe_code)]` + rust-best-practices compliant).
  - Switching active panes (`set_active_pane`) or opening a conflict banner cancels any open path jump and calls `tx.blur()` (or cancels via UI state) so focus never becomes stranded.
  - Because `text_input` is only placed in the element tree while `state.path_jump.is_some()`, normal idle rendering has no focused text input or caret blink timer, strictly preserving `at-rest frames 0`.
- **Rationale**: Reusing the top bar matches macOS Finder/browser location bars, avoids modal popup z-order complexity, and keeps `on_edit` 100% panic-free.
- **Alternatives considered**: A centered floating Go-to-Folder modal overlay (more layout chrome for no functional gain over an inline top-bar editor).

## Risks / Trade-offs

- **[Rune `Key::Command` with Shift (`⇧⌘G`)]** → On macOS, `⇧⌘G` may arrive as `Key::Command('G')` or `Key::Command('g')` with `mods.cmd && mods.shift` (or via `tx.key_base()`). Using the existing `is_letter_key(&ev.key, tx.key_base(), 'g')` helper guarantees reliable matching across macOS keyboard layouts and headless tests.
- **[Focus loss when clicking a pane while path editor is open]** → Clicking an inactive pane calls `set_active_pane`, which cancels `path_jump`; clicking a row in the active pane (`click_row`) should also cancel `path_jump` and call `tx.blur()` so keyboard navigation immediately resumes on the clicked pane.
- **[Caret blink animation while path editor is actively open]** → While the user is actively typing in the path field, Rune's text field may blink the caret; as soon as the user submits or presses `Escape`, `path_jump` becomes `None` and the `text_input` unmounts, returning the window to `at-rest frames 0`.
