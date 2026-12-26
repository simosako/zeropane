# Tasks

## 1. Finder & Path Formatting Helper Module

- [x] 1.1 Create `src/finder.rs` and register `mod finder;` in `src/main.rs` with `MAX_REVEAL_BATCH` (100), `format_paths_for_clipboard`, `FinderLaunchError`, `build_reveal_args`, `build_open_dir_args`, `reveal_in_finder` (checking `fs::symlink_metadata` so broken symlinks remain revealable), and `open_dir_in_finder` (checking `is_dir`), and verify `cargo test finder::tests` passes covering single/multi path formatting, argument vectors, missing paths, broken symlinks, and non-directory errors.

## 2. AppState Actions, Key Bindings, and Context Menus

- [x] 2.1 Implement `copy_selected_paths_to_clipboard` (falling back to `active_pane().cwd` when `action_targets()` is empty, writing plain text via `Tx::copy` with no file URLs, and guarding `window_closed`) and `copy_pane_path_to_clipboard` in `src/app.rs`, and verify runtime tests confirm single-entry, newline-joined multi-selection, `..`/empty-dir fallback, pane-background folder copy, status notices, and that a subsequent `⌘V` reports no clipboard files.
- [x] 2.2 Implement `reveal_active_in_finder` (using `open -R` for 1..=`MAX_REVEAL_BATCH` targets, falling back to opening `cwd` when no real entry is selected or selection exceeds `MAX_REVEAL_BATCH`), `open_pane_in_finder`, off-thread `launch_finder` (`rune::task::spawn("zeropane-finder-launch", ...)` with a headless/test `#[cfg(test)]` `last_finder_launch` seam), and `finish_finder_launch` in `src/app.rs`, and verify tests confirm single, batch, fallback, batch-cap fallback, unreadable-pane rejection, error notice formatting, and window-closed standby guards without spawning external Finder processes.
- [x] 2.3 Wire `⌥⌘C` (`Copy Path`) and `⌥⌘R` (`Reveal in Finder`) in `AppState::on_key_capture`, and verify runtime tests confirm both shortcuts fire during normal browsing and yield cleanly when inline text fields, conflict banners, or modal popovers are active.
- [x] 2.4 Add `Reveal in Finder` (`⌥⌘R`) and `Copy Path` / `Copy N Paths` (`⌥⌘C`) to single-entry and multi-selection context menus, add `Open in Finder` (disabled on pane load error) and `Copy Folder Path` to the empty pane background context menu while keeping the synthetic `..` parent menu minimal, wire `handle_context_menu_action` dispatch, and verify existing and new popup menu tests pass in `src/app.rs` and `src/ui.rs`.

## 3. macOS Menu Bar Integration and Documentation

- [x] 3.1 Add `File -> Reveal in Finder` (`file-reveal-in-finder`, `alt+cmd+r`, `keys_first`) alongside `Open in <Terminal>` and `Edit -> Copy Path` (`edit-copy-path`, `alt+cmd+c`, `keys_first`) in `src/menu.rs`, and verify `cargo test menu::tests` confirms menu locations, key equivalents, `keys_first` flags, unique IDs, and zero duplicate standard items.
- [x] 3.2 Document `⌥⌘C` (Copy Path) and `⌥⌘R` (Reveal in Finder / Open in Finder) in `README.md` (Features and Keyboard Shortcuts sections) and verify the documented shortcuts and labels match `src/menu.rs` and `src/app.rs`.

## 4. End-to-End Verification

- [x] 4.1 Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test`, confirming zero warnings and all unit/runtime tests pass cleanly.
