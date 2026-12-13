# Tasks

## 1. Path Resolution Helper

- [x] 1.1 Add `JumpTarget` (`Directory` / `SelectInParent`) and `resolve_jump_path` to `src/fs.rs` supporting whitespace trimming, `~` / `~/...` expansion, pane-relative paths, lexical `.`/`..` normalization, `.app` bundle and regular file parent targeting, and clear error messages for missing or empty paths; verify with `cargo test fs::`.

## 2. Manual Refresh and Path Jump State in AppState

- [x] 2.1 Add `refresh_active_pane` (`⌘R`) and `refresh_both_panes` (`⇧⌘R`) to `AppState` in `src/app.rs` preserving selected item name / cursor proximity / scroll offset and forcing open Quick Look preview reload on manual refresh, plus `PathJumpState` (`path_jump: Option<PathJumpMeta>` + `path_jump_edit: TextEdit`), `open_path_jump` (`⇧⌘G` / `⌘L`), `submit_path_jump`, and `cancel_path_jump` (`Escape` / pane switch / row click / conflict banner); verify with `cargo test app::` covering `⌘R`, `⇧⌘R`, Quick Look refresh sync, `⇧⌘G`/`⌘L` open/submit/cancel, file-path parent jump, invalid-path error preservation, and conflict-banner precedence.

## 3. Inline Top-Bar Path Editor UI and Headless Scene

- [x] 3.1 Render the inline dark single-line `text_input` path editor (with error indicator and `Return`/`Esc` hints) in `top_bar` in `src/ui.rs` when `state.path_jump` is active, add the deterministic `path-jump` scene in `src/main.rs`, and verify with `cargo test ui::` covering rendering, typing/submitting, and `Escape` cancellation in headless Rune `Runtime`.

## 4. End-to-End Verification

- [x] 4.1 Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `rune check`, headless Rune snapshot verification (`--scene default` confirming `at-rest frames 0` and `--scene path-jump` visually verified), and `codegraph sync`.
