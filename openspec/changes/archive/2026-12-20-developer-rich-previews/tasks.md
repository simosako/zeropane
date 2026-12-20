# Tasks

## 1. Feature Configuration (`Cargo.toml`)

- [x] 1.1 Enable `"mermaid"` and `"ansi-log"` features on `rune-kit-core` in `Cargo.toml` (`features = ["markdown", "syntax", "mermaid", "ansi-log"]`), run `cargo check`, and verify `Cargo.lock` adds only workspace-internal `rune-mermaid` with zero new third-party crates.

## 2. Classification and Off-Thread Preview Loaders (`src/preview.rs`)

- [x] 2.1 Add `PreviewKind::Mermaid`, `PreviewKind::Diff`, and `PreviewKind::AnsiLog` classification for `.mmd`/`.mermaid`, `.diff`/`.patch`, and `.ansi`/`.ans` (case-insensitive), plus `contains_ansi_csi` auto-detection for plain-text / `.log` files containing `\x1b[`; verify with unit tests in `src/preview.rs`.
- [x] 2.2 Implement off-thread loaders and preview models (`MermaidLoaded`, `MermaidPreview`, `DiffLoaded`, `DiffPreviewMeta`, `AnsiLogLoaded`, `AnsiLogPreviewMeta`, `PreviewPayload::{Mermaid, Diff, AnsiLog}`, `PreviewContent::{Mermaid, Diff, AnsiLog}`), reusing the 256 KiB UTF-8 reader with binary fallback, non-diff `.diff` fallback to highlighted text, and subtitle diff summary formatting; verify with unit tests in `src/preview.rs` covering valid inputs, 256 KiB truncation, empty/non-diff fallback, plain vs ANSI `.log`, and binary fallback.

## 3. Application State Ownership, Mode Toggles, and Cleanup (`src/app.rs`)

- [x] 3.1 Store owned `diff_preview_state: DiffState` and `ansi_log_state: AnsiLog` on `AppState`, wire `PreviewPayload::{Mermaid, Diff, AnsiLog}` in `apply_preview_outcome` (syncing `diff_preview_state` wrap/mode and clearing unused auxiliary buffers), and clear both buffers on `close_preview`, `set_active_pane`, and `refresh_preview_for_active`; verify with unit tests in `src/app.rs`.
- [x] 3.2 Implement `toggle_mermaid_view_mode` (`Rendered` <-> `Source` with lazy source highlight), `toggle_diff_view_mode` (`Unified` <-> `Split`), and sync `toggle_preview_wrap` (`⌥Z`) with `diff_preview_state.set_wrap`; verify with unit tests in `src/app.rs`.

## 4. Quick Look UI Views and Headless Scenes (`src/ui.rs`, `src/main.rs`)

- [x] 4.1 Implement `preview_mermaid_body`, `preview_diff_body`, and `preview_ansi_log_body` in `src/ui.rs`, add compact header toggles (`Source`/`Rendered` for Mermaid, `Split`/`Unified` for Diff), update `Wrap` visibility for Diff, ANSI log, and Mermaid `Source` mode (hidden in Mermaid `Rendered`), and verify with headless UI tests in `src/ui.rs` covering mode toggles, invalid Mermaid fallback, truncation banners, and `Wrap` behavior.
- [x] 4.2 Add deterministic headless scenes `preview-mermaid`, `preview-diff`, and `preview-ansi-log` (plus a Mermaid fence inside `preview-markdown`) in `src/main.rs`, and verify visual layouts, accessibility trees, and `at-rest frames 0` via Rune `--tree` and `--snap`.

## 5. End-to-End Verification

- [x] 5.1 Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, and `codegraph sync`, confirming all checks pass with zero warnings and `#![forbid(unsafe_code)]` intact.
