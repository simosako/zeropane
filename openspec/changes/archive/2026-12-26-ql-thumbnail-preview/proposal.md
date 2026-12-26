# Proposal

## Why

In zeropane's opposite-pane Quick Look preview, files outside the built-in native previewers—such as Microsoft Office and iWork documents (`.docx`, `.xlsx`, `.pptx`, `.pages`, `.numbers`, `.key`), Apple and design image formats (`.heic`, `.heif`, `.avif`, `.tiff`, `.psd`, camera RAW), fonts, 3D models, and files backed by user-installed third-party Quick Look extensions—currently display only a text-only metadata card. Integrating macOS `QLThumbnailGenerator` lets users visually inspect these files immediately without bundling heavy format decoders, inflating binary size, or risking in-process crashes from untrusted third-party parsers.

## What Changes

- Add an isolated macOS FFI boundary (`src/macos_ql_thumb.rs`) using typed `objc2` bindings (`objc2-quick-look-thumbnailing`, `objc2-core-graphics`, `block2`, plus existing `objc2` / `objc2-foundation` / `objc2-core-foundation` crates already in `Cargo.lock`) with minimal feature sets (`default-features = false`) to request content-only thumbnails (`QLThumbnailGenerationRequestRepresentationTypeThumbnail`, excluding generic system file icons) off the UI thread with cooperative cancellation (`cancelRequest:`) and a bounded timeout.
- Keep regular-file metadata display instant via progressive loading: eligible unsupported regular files render their structured metadata card immediately and asynchronously request a Quick Look thumbnail off the UI thread; when a content thumbnail is returned, upgrade the preview into a hybrid layout showing the aspect-fitted thumbnail above compact file metadata (`Kind`, `Size`, `Modified`, `Location`, and open hint).
- Scope thumbnail generation strictly to eligible regular files (`EntryKind::File`) that fall back to metadata because their format is unsupported by built-in native previewers:
  - Exclude directories, parent (`..`), and macOS `.app` bundles (preserving existing metadata cards and automatic recursive directory size calculation).
  - Exclude native-preview error fallbacks (e.g., corrupt images/ZIPs, oversized or password-protected PDFs, corrupt media) so explicit failure explanations remain intact.
  - Skip known non-thumbnailable binary/system extensions (e.g., `.DS_Store`, `.o`, `.a`, `.dylib`, `.so`, `.wasm`, `.dmg`, `.pkg`, `.sqlite`, unsupported compressed archive extensions) to avoid unnecessary XPC round-trips.
- Expand human-readable `kind_label` classification in `src/preview/classify.rs` for common Office, iWork, modern image/RAW, design, font, e-book, and 3D file extensions.
- Enforce strict memory, cancellation, and zero-idle-redraw discipline: rasterize at a display-bounded resolution (`<= 1920 px`), hold no in-app thumbnail cache (relying on macOS's Quick Look cache), cancel active `QLThumbnailGenerationRequest` jobs immediately on cursor movement, preview close, directory navigation, or `⌘W` standby, and release GPU image handles promptly.
- Add headless UI scene coverage and unit/integration tests for classification, skip-list filtering, progressive upgrade, fallback retention, and cancellation.

## Capabilities

### New Capabilities
- *(None — extends the existing `quick-look-preview` capability.)*

### Modified Capabilities
- `quick-look-preview`: Add progressive, cancellable macOS `QLThumbnailGenerator` content-thumbnail generation and hybrid thumbnail + metadata presentation for eligible unsupported regular files, while preserving immediate metadata rendering, non-file exclusions, native-preview error fallbacks, and zero-idle resource release discipline.

## Impact

- **Dependencies (`Cargo.toml` / `Cargo.lock`)**:
  - Adds 3 lightweight crates matching existing `Cargo.lock` versions (`block2 = "0.6"`, `objc2-quick-look-thumbnailing = "0.3"`, `objc2-core-graphics = "0.3"`) with `default-features = false` (avoiding `objc2-app-kit`, `objc2-ui-kit`, and `objc2-uniform-type-identifiers`).
  - Promotes already-present `objc2` (`0.6`), `objc2-foundation` (`0.3`), and `objc2-core-foundation` (`0.3`) from transitive to direct dependencies with minimal features.
  - Estimated release binary impact: ~30–80 KB (< 0.3% of the current ~28 MB stripped LTO binary), with zero Rune fork patches required.
- **Affected Code**:
  - New FFI module: `src/macos_ql_thumb.rs` (localized `#[expect(unsafe_code)]`; rest of crate stays `#![deny(unsafe_code)]`)
  - Preview classification & models: `src/preview/classify.rs`, `src/preview/mod.rs`, `src/preview/rich.rs`, `src/preview/tests.rs`
  - App lifecycle & cancellation: `src/app/mod.rs`, `src/app/preview.rs`, `src/app/tests/`
  - UI & headless verification: `src/ui/preview.rs`, `src/ui/tests.rs`, `src/scenes.rs`
  - Module registration: `src/main.rs`
