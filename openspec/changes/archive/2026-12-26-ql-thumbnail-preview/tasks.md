# Tasks

## 1. Dependencies & Isolated macOS Thumbnail FFI

- [x] 1.1 Add minimal-feature `objc2` dependencies (`block2`, `objc2-quick-look-thumbnailing`, `objc2-core-graphics`, plus direct `objc2`, `objc2-foundation`, `objc2-core-foundation` with `default-features = false`) to `Cargo.toml`, and verify `cargo check` succeeds and `cargo tree -d` reports zero duplicate `objc2*` crate versions and zero `objc2-app-kit` / `objc2-ui-kit` crates.
- [x] 1.2 Implement the isolated macOS FFI module `src/macos_ql_thumb.rs` (registered in `src/main.rs`) wrapping `QLThumbnailGenerator::sharedGenerator`, `QLThumbnailGenerationRequest` (`representationTypes = Thumbnail` only, `iconMode = false`, max 960 pt @ 2x), cooperative `ThumbnailCancelHandle` (`cancelRequest:`), bounded 3 s timeout, and `CGImage` → bounded straight-alpha sRGB RGBA8 conversion with explicit `// SAFETY:` comments, keeping `#![deny(unsafe_code)]` across all other modules; verify with `cargo test macos_ql_thumb` covering straight-alpha un-premultiplication, dimension capping, pre-cancelled handles, and non-existent/empty file `None` returns.

## 2. Classification, Skip-List, and Preview Payload Eligibility

- [x] 2.1 Update `src/preview/classify.rs` to add descriptive `kind_label` mappings for common Office, iWork, OpenDocument, RTF, EPUB, HEIF/AVIF/TIFF/PSD/AI/EPS/RAW, and 3D formats, and add an explicit thumbnail skip-list helper excluding non-thumbnailable binary/system/archive types (`.DS_Store`, `.o`, `.a`, `.dylib`, `.so`, `.wasm`, `.dmg`, `.pkg`, `.sqlite`, `.tar`/`.gz`/`.7z`/`.rar`, etc.); verify with unit tests in `src/preview/tests.rs`.
- [x] 2.2 Extend `src/preview/mod.rs` and `src/preview/rich.rs` so `PreviewPayload::Metadata` / `MetadataPreview` tracks `thumbnail_eligible` (true only for eligible unsupported `EntryKind::File` targets and unknown-extension binary fallbacks, false for directories, `..`, `.app` bundles, skip-listed extensions, and native-preview error fallbacks) and optional `ThumbnailPreview` state (`image`, `status`); verify with `cargo test preview::tests` covering eligibility and fallback invariants.

## 3. Progressive Async Lifecycle & Cancellation in AppState

- [x] 3.1 Wire a dedicated cancellable thumbnail job slot (`ActivePreviewThumbnailJob` with generation counter, `ThumbnailCancelHandle`, and result channel/receiver) into `src/app/mod.rs` and `src/app/preview.rs`: render the metadata card immediately on `apply_preview_outcome`, spawn `macos_ql_thumb::generate_thumbnail` off the UI thread when `thumbnail_eligible` is true, upload completed RGBA pixels via `ImageCache::rgba` in `apply_thumbnail_outcome`, and poll readiness in `poll_image_readiness`. Verify with unit tests in `src/app/tests/` covering progressive upgrade, stale-path/stale-generation discard, and no-thumbnail metadata retention.
- [x] 3.2 Hook thumbnail job cancellation into `teardown_preview_resources()` so moving the cursor, switching panes, navigating directories, refreshing, closing Quick Look (`Space`/`Escape`), or entering `⌘W` standby cancels `QLThumbnailGenerationRequest` immediately and drops thumbnail image handles with zero idle redraws; verify with lifecycle unit tests in `src/app/tests/`.

## 4. Hybrid Thumbnail + Metadata UI & Headless Scene

- [x] 4.1 Update `src/ui/preview.rs` so `preview_metadata_body` renders the existing centered metadata card when no thumbnail is ready and upgrades smoothly to the hybrid layout (aspect-fitted framed thumbnail stage above compact `Kind`, `Size`, `Modified`, `Location`, and open-with-default-app hint) once a thumbnail image is ready; ensure non-thumbnail metadata views remain visually unchanged.
- [x] 4.2 Add a deterministic `quick-look-thumbnail` devtools scene in `src/scenes.rs` using a synthesized RGBA image uploaded through `ImageCache::rgba`, and add headless UI tests in `src/ui/tests.rs` asserting both metadata-only and hybrid thumbnail-plus-metadata tree structure, key presence, and clean teardown on preview close; verify with `cargo test ui::tests` and `cargo run --features devtools -- --scene quick-look-thumbnail --tree`.

## 5. End-to-End Verification & Resource Check

- [x] 5.1 Run full quality gates (`cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo clippy --features devtools --all-targets -- -D warnings`, `cargo test`), verify headless snapshot rendering (`cargo run --features devtools -- --scene quick-look-thumbnail --snap /tmp/ql-thumb.png`), and confirm `cargo build --release` binary size remains within the expected lightweight budget.
- [x] 5.2 Perform a manual macOS smoke check (`cargo run`) across eligible files (e.g., `.heic` / `.docx` / `.pages` / `.psd`), skip-listed files (`.dmg` / `.o` / `.DS_Store`), directories / `.app` bundles, rapid cursor navigation, and `⌘W` standby to verify instant metadata display, progressive thumbnail upgrade, clean cancellation, and zero idle CPU/GPU usage.

## Workflow follow-up

- Update `design/roadmap.md` and archive `ql-thumbnail-preview` via `openspec-archive-change` once implementation and review are complete.
