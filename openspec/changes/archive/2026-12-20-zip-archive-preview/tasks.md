# Tasks

## 1. Archive Preview Model and Pure-Rust ZIP Central Directory Reader

- [x] 1.1 Add `ArchiveEntry`, `ArchivePreview`, `PreviewKind::Archive`, `PreviewPayload::Archive`, `PreviewContent::Archive`, and archive bounds constants (`ARCHIVE_PREVIEW_MAX_ENTRIES = 2_000`, `ARCHIVE_CD_MAX_BYTES = 4 * 1024 * 1024`) in `src/preview.rs`, and route `.zip` (case-insensitive) in `classify_path` to `PreviewKind::Archive { kind_label: "ZIP archive" }` while keeping other archive extensions on `PreviewKind::Metadata`; verify classification unit tests pass with `cargo test preview::tests`
- [x] 1.2 Implement the pure-Rust read-only ZIP Central Directory reader (EOCD backward scan, ZIP64 EOCD locator/record and ZIP64 extra-field resolution, multi-disk rejection, bounded CD read and entry cap, encryption flag and directory detection, lossy UTF-8 filename decoding, path sorting, and metadata fallback on invalid/corrupt/multi-disk ZIPs) in `src/preview.rs` and wire it into `load_preview`; verify unit tests covering valid ZIPs (files, directories, compressed vs stored, Japanese UTF-8 filenames, non-UTF-8 fallback), encrypted entries, empty ZIPs, ZIP64 records, entry-cap and CD-byte-cap truncation, and corrupt/non-ZIP/multi-disk fallback pass with `cargo test preview::tests`

## 2. App State Wiring and Virtualized Archive Preview UI

- [x] 2.1 Handle `PreviewPayload::Archive` in `src/app.rs` (`apply_preview_outcome`) and update `PreviewState::subtitle` in `src/preview.rs` to append the archive item count when `PreviewContent::Archive` is active; verify `cargo test app::tests` passes including preview transition and payload release on close/switch
- [x] 2.2 Implement `preview_archive_body` in `src/ui.rs` (summary strip with item count, uncompressed total, savings percentage, and encryption badge; truncation banner when capped; empty-archive placeholder; `Name` / `Size` / `Packed` column header; virtualized rows via `virtual_rows_version` and `virtual_rows_key_with` using existing folder/file icons and `fs::format_bytes`) while ensuring the `Wrap` header button stays hidden for archive previews; add headless UI tests in `src/ui.rs` verifying normal, encrypted, empty, and truncated archive renders and verify `cargo test ui::tests` passes

## 3. End-to-End Verification and Headless Visual Check

- [x] 3.1 Add a deterministic Quick Look ZIP archive preview scene in `src/main.rs` (if aligned with existing `scene_preview_*` scenes) or inspect an archive preview headlessly via Rune `--tree` and `--snap` to verify layout alignment, column truncation, summary bar, and visual consistency with `design/mock.jpg`
- [x] 3.2 Run full quality gates (`cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`) and verify `Cargo.toml` / `Cargo.lock` remain free of new dependencies and `#![forbid(unsafe_code)]` holds with zero warnings
