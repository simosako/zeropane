# Design

## Context

See `proposal.md` for motivation and scope.

zeropane already follows an established pattern for macOS external-app integration introduced by `open-in-terminal`:
- `src/terminal.rs` encapsulates pure argument builders, path validation, error types, and off-UI-thread `/usr/bin/open` execution.
- `src/app.rs` coordinates active-pane target resolution, key capture (`on_key_capture`), native context menu builders (`build_entry_context_menu`, `build_batch_context_menu`, `build_pane_context_menu`), `rune::task::spawn` + `AppHandle::update` callbacks, and headless-safe test seams (`if let Some(handle) = self.app_handle.clone()`).
- `src/menu.rs` constructs native macOS menu items via `menu_item_with_shortcut` with `.keys_first()` so window/text-field handlers take priority over menu accelerators.
- Rune's `Tx::copy(String)` writes plain UTF-8 text to the macOS pasteboard (unlike `Tx::copy_rich` with `.with_files(...)` used by `⌘C`), and Rune's macOS native menu builder merges `MenuItem::new(...).menu("Edit")` cleanly into the existing standard `Edit` menu ahead of AppKit's trailing system items.

Because the next roadmap milestone will modularize `src/app.rs`, keeping Finder launch and path-formatting logic in a dedicated small module (`src/finder.rs`) avoids adding unnecessary bulk to `src/app.rs`.

## Goals / Non-Goals

**Goals:**
- Implement `Copy Path` (`⌥⌘C`) and `Reveal in Finder` (`⌥⌘R`) / `Open in Finder` with macOS Finder-native conventions, zero new dependencies, zero `unsafe` code (`#![deny(unsafe_code)]`), and zero idle CPU/GPU cost.
- Keep all external `/usr/bin/open` invocations off the UI thread with explicit, user-readable error handling and deterministic headless/test behavior.
- Integrate cleanly into macOS `File` and `Edit` menus without duplicating standard menu items or breaking `Edit -> Undo` / `Edit -> Redo` validation.

**Non-Goals:**
- Shell-escaped path quoting variants (e.g., POSIX backslash-escaped or `file://` URL copy) — raw absolute POSIX paths match macOS Finder's `⌥⌘C` behavior and avoid extra menu clutter.
- `.zip` compression/extraction via `ditto` (scheduled after transfer progress & cancellation).
- Opening arbitrary third-party apps ("Open With…") or AppleScript/Finder Scripting Bridge automation.

## Decisions

### 1. Dedicated `src/finder.rs` helper module
- **Decision**: Place path formatting (`format_paths_for_clipboard`), `/usr/bin/open` argument construction (`build_reveal_args`, `build_open_dir_args`), `FinderLaunchError`, and off-UI-thread launchers (`reveal_in_finder`, `open_dir_in_finder`) in a new focused `src/finder.rs` module.
- **Rationale**: Mirrors `src/terminal.rs`, keeps `src/app.rs` lean ahead of the upcoming modularization refactor, and enables fast, deterministic unit tests without spawning Finder.
- **Alternative considered**: Adding helpers directly into `src/ops.rs` or `src/app.rs`. Rejected because `src/ops.rs` is focused on mutating filesystem operations and `src/app.rs` is already ~11.4k LOC.

### 2. Plain-text-only clipboard write via `Tx::copy`
- **Decision**: Write copied path(s) using `tx.copy(formatted_text)` (single path as-is; multiple paths joined with `\n` in display order from `action_targets()`), never `tx.copy_rich(...with_files(...))`.
- **Rationale**: Matches Finder's `⌥⌘C` ("Copy as Pathname"). Ensures pasting into Terminal, editors, or chat inserts raw paths, and ensures pressing `⌘V` / `⌥⌘V` in zeropane afterward sees zero clipboard files rather than unexpectedly copying files.
- **Fallback**: When `⌥⌘C` or `Edit -> Copy Path` runs with no real entry selected (`action_targets().is_empty()`, e.g., cursor on `..` or empty directory), copy `active_pane().cwd` as plain text. For empty pane background `Copy Folder Path`, always copy `pane(side).cwd` regardless of any prior row selection.

### 3. `/usr/bin/open -R` vs `/usr/bin/open` semantics and shortcut (`⌥⌘R`)
- **Decision**:
  - Single or multi-selected real entries (`Reveal in Finder`, `⌥⌘R`, row/batch context menus) run `/usr/bin/open -R <path1> [path2 ...]`.
  - Empty pane background (`Open in Finder`) and fallback `⌥⌘R` / `File -> Reveal in Finder` when no real entry is selected (`..` or empty directory) run `/usr/bin/open <cwd>`.
  - Validate existence before invoking `/usr/bin/open` (`path.exists()` for reveal targets; `dir.is_dir()` for directory open) so missing paths produce clear, immediate error messages rather than opaque `open(1)` stderr.
  - Use `⌥⌘R` (`alt+cmd+r`) for `File -> Reveal in Finder` because `⌘R` (Refresh Active) and `⇧⌘R` (Refresh Both) are already bound, whereas `⌥⌘R` is unused and mnemonically aligned with `R` (Reveal).
- **Rationale**: Using `/usr/bin/open` directly avoids AppleScript/Automation permission dialogs, preserves spaces/Unicode in paths without shell quoting, and leverages Finder's native support for revealing multiple sibling items in one window.
- **Alternative considered**: Always using `open -R <cwd>` for pane background. Rejected because users right-clicking empty space inside a folder expect Finder to show that folder's contents (`Open in Finder`), symmetric with `Open in <Terminal>`.

### 4. macOS Menu Bar Integration (`Edit -> Copy Path` & `File -> Reveal in Finder`)
- **Decision**:
  - Add `File -> Reveal in Finder` (`id: "file-reveal-in-finder"`, `alt+cmd+r`, `keys_first`) immediately next to `File -> Open in <Terminal>` (`ctrl+cmd+t`).
  - Add `Edit -> Copy Path` (`id: "edit-copy-path"`, `alt+cmd+c`, `keys_first`) in the `"Edit"` menu.
- **Rationale**: Rune's macOS native menu layer (`default_macos.rs`) merges `Location::Named("Edit")` items into the existing standard `Edit` menu while keeping `Undo`/`Redo` validation and system trailing items intact. Using `keys_first` ensures `on_key_capture` runs first when the window is focused, so inline text fields (`tx.text_focused()`) and modal overlays (`pending_conflict`, `bookmarks_popover`, `terminal_picker`) remain protected.
- **Standby guard**: Mirror `open_active_pane_in_terminal` by returning `false` cleanly if `self.window_closed` is true when menu actions fire in Dock standby.

### 5. Headless & Test Safety
- **Decision**: Follow the exact `open_directory_in_terminal` pattern in `AppState`: when `self.app_handle` is `Some(handle)`, spawn a named background task (`rune::task::spawn("zeropane-finder-launch", ...)`) and report completion on the UI thread via `handle.update(...)`; when `self.app_handle` is `None` (headless scenes / `Runtime` tests), record the invocation in a `#[cfg(test)]` field (`last_finder_launch`) and call `finish_finder_launch(..., Ok(()))` without spawning `/usr/bin/open`.
- **Rationale**: Guarantees automated `cargo test` and headless `--snap`/`--script` runs never pop up Finder windows on developer machines or CI runners.

## Risks / Trade-offs

- **[Very large multi-selection passed to `/usr/bin/open -R`]**: Passing hundreds or thousands of paths to `open -R` could make Finder sluggish or approach process argument limits. → **Mitigation**: Cap direct `open -R` batch launches at `MAX_REVEAL_BATCH` (100 items); when a selection exceeds the cap, fall back to opening the pane's current directory in Finder (`/usr/bin/open <cwd>`) and surface a concise status notice explaining that the folder was opened instead.
- **[Standard `Edit` menu ordering/validation interaction]**: Adding a custom item to `"Edit"` must not regress `Edit -> Undo` / `Edit -> Redo` `validateMenuItem:` behavior added in v0.3.8. → **Mitigation**: Verify `menu::tests` cover the new `Edit` and `File` menu entries, and perform a quick live macOS menu bar check if needed; Rune's `sync_standard_objc` specifically supports app items inside `"Edit"`.
- **[Symlinks / non-existent entries on stale panes]**: A symlink whose target is broken fails `Path::exists()` even though the symlink itself exists on disk (`symlink_metadata().is_ok()`). → **Mitigation**: Use `fs::symlink_metadata(path).is_ok()` for reveal targets so broken symlinks can still be revealed in Finder just like regular files.
