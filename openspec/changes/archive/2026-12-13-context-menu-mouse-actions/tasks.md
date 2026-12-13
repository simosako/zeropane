# Tasks

## 1. Context Menu Builders & Action Routing in `AppState`

- [x] 1.1 Add `set_pane_sort(&mut self, side: PaneSide, sort: SortSpec, tx: &mut Tx)` plus `PopupMenu` builders (`build_entry_context_menu`, `build_batch_context_menu`, `build_parent_context_menu`, `build_pane_context_menu`) with native shortcut labels, destructive Trash styling, checkmarks (`Show Hidden Files`, `Sort By` submenu), and busy/conflict/error enablement guards in `src/app.rs`; verify with unit tests in `src/app.rs` (`cargo test app::`).
- [x] 1.2 Add `open_row_context_menu`, `open_pane_context_menu` (with on-demand `tx.read_clipboard` inspection for Paste/Move Items Here enablement and counts), and `handle_context_menu_action` in `src/app.rs`, implementing Finder-familiar selection preservation on multi-selected rows, single-row retargeting on unselected rows, and safe `..` parent handling; verify with Rune `Runtime` + `PopupMenu` tests in `src/app.rs` (`cargo test app::`).

## 2. UI Right-Click Wiring, Hit-Testing & Documentation

- [x] 2.1 Wire `.on_secondary_press(...)` onto `entry_row` (omitted while `is_renaming` so native text-input menus stay intact) and onto `virtual_entry_list` (pane empty background) in `src/ui.rs`; verify row vs. multi-selection vs. parent vs. empty-background hit-testing and menu resolution via Rune `Runtime` (`secondary_down`/`secondary_up`, `popup_menu()`, `resolve_popup(...)`) in `src/ui.rs` (`cargo test ui::`).
- [x] 2.2 Update `README.md` to document right-click / `⌃+Click` native macOS context menus (single entry, multi-selection batch, and pane empty-area actions) and update `design/roadmap.md` if needed to reflect the exact Rune `on_secondary_press` + `Tx::popup_menu` implementation; verify documentation matches implemented behavior.

## 3. End-to-End Quality & Verification

- [x] 3.1 Run full static, test, and headless verification: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `rune check`, headless snapshot check (`default` confirming `at-rest frames 0`), and `codegraph sync`.
