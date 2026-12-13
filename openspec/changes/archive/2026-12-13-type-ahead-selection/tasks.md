# Tasks

## 1. Pane Prefix Matching and Cycling

- [x] 1.1 Add case-insensitive prefix matching (`select_by_prefix`) and repeated-letter wrap-around cycling (`cycle_by_char`) to `PaneState` in `src/pane.rs`, skipping `EntryKind::Parent` (`..`), and verify with `cargo test pane::` covering single-character jumps, multi-character prefixes, repeated-letter cycling with wrap-around, dotfiles, and non-matching queries.

## 2. Timer-Free Type-Ahead Routing in Application State

- [x] 2.1 Add `TypeAheadState` (`query`, `last_key_at`, 700 ms lazy timeout) and `handle_type_ahead_at` to `AppState` in `src/app.rs`, route printable `Key::Text` events (without `cmd`/`ctrl`/`alt`, excluding `Space`) in `on_key_capture`, synchronize viewport scroll and open Quick Look preview on selection change, clear the buffer on `Space`/navigation/clicks/pane switches/directory changes/file ops, and preserve conflict banner priority; verify with `cargo test app::` covering prefix refinement, 700 ms timeout expiry, repeated-letter cycling vs doubled-prefix match (e.g., `ff`), `f` → `Space` Quick Look flow, and conflict banner precedence.

## 3. End-to-End Verification

- [x] 3.1 Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `rune check`, headless Rune verification confirming `at-rest frames 0`, and `codegraph sync`.
