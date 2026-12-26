# Design

## Context

See `proposal.md` for motivation and `specs/quick-look-preview/spec.md` for observable requirements.

Today, zeropane's opposite-pane Quick Look pipeline runs off the UI thread through `AppState::preview_loader` (`rune::Latest<PreviewOutcome>`) and renders GPU textures through `ImageCache::rgba(width, height, rgba)` (already used by `PdfDocumentPreview` in `src/app/preview.rs`). For directories and `.app` bundles, `AppState` already uses a two-stage progressive pattern: `preview_loader` returns `PreviewPayload::Metadata` immediately so the metadata card appears without delay, and `apply_preview_outcome` starts a secondary cancellable background job (`start_preview_dir_size`) that updates the preview in place upon completion.

On the dependency side, `Cargo.lock` already includes `objc2 0.6.5`, `objc2-foundation 0.3.2`, `objc2-core-foundation 0.3.2`, and `bitflags 2.13.2` (via `trash 5.4.1` and `notify 8.2.2`), and the crate enforces `#![deny(unsafe_code)]` with isolated FFI modules such as `src/macos_clone.rs`. No changes to the pinned `simosako/rune` fork are needed.

## Goals / Non-Goals

**Goals:**
- Generate bounded, content-only macOS Quick Look thumbnails off the UI thread via `QuickLookThumbnailing.framework` (`QLThumbnailGenerator`) using typed `objc2` bindings.
- Keep metadata rendering instantaneous through progressive upgrade from `MetadataPreview` to a hybrid thumbnail-above-metadata layout.
- Isolate all `unsafe` Objective-C / CoreGraphics interop inside a single dedicated module (`src/macos_ql_thumb.rs`) with explicit `// SAFETY:` comments and deterministic unit tests.
- Enforce strict resource bounds: `<= 1920 px` output edge, bounded generation timeout (3 s), prompt `cancelRequest:` on cursor change / close / `⌘W` standby, zero in-app thumbnail cache, and zero idle redraws.
- Keep dependency and binary size overhead minimal by disabling default features on `objc2-*` crates (`default-features = false`) and matching existing `Cargo.lock` versions (`0.6` / `0.3`).

**Non-Goals:**
- Multi-page pagination, text selection, or interactive controls for third-party document formats (Office, iWork, PSD, etc.).
- Thumbnail generation for directories, `..`, `.app` bundles, or directory-backed package formats (which remain `EntryKind::Directory` / `EntryKind::AppBundle`).
- In-app persistent or in-memory LRU thumbnail caching (macOS's Quick Look service already caches thumbnails out-of-process).
- Replacing or overriding existing built-in native previewers (text/code, Markdown, Mermaid, diff, ANSI log, built-in images, PDF, AVFoundation media, ZIP) or their explicit error fallback messages.
- Any `simosako/rune` fork patches.

## Decisions

### 1. Typed `objc2` Bindings with Minimal Feature Flags
- **Choice**: Add `block2 = "0.6"`, `objc2-quick-look-thumbnailing = "0.3"`, and `objc2-core-graphics = "0.3"` with `default-features = false`, and promote existing `objc2 = "0.6"`, `objc2-foundation = "0.3"`, and `objc2-core-foundation = "0.3"` to direct dependencies with minimal feature flags.
- **Key detail**: `objc2-quick-look-thumbnailing`'s default features enable `objc2-app-kit` and `objc2-ui-kit`. Setting `default-features = false` with `["std", "QLThumbnailGenerator", "QLThumbnailGenerationRequest", "QLThumbnailRepresentation", "QLThumbnailErrors", "block2", "objc2-core-foundation", "objc2-core-graphics"]` avoids pulling AppKit/UIKit/UTType binding crates entirely and adds only 3 lightweight crates with zero version duplication in `Cargo.lock`.
- **Alternatives considered**:
  - *Raw `objc2::msg_send!` + manual `extern "C"` CoreGraphics*: Saves 2 binding crates, but increases manual `unsafe` selector/signature risk for negligible (~20–40 KB) binary difference under `lto = "fat"` + `strip = "symbols"`.
  - *Objective-C `.m` shim + `cc` build-dependency*: Zero runtime crates, but introduces `build.rs` and mixed Objective-C source into a pure-Rust repository.
  - *`/usr/bin/qlmanage -t` subprocess*: Unsupported Apple debugging CLI with temp-file I/O, spawn latency, and poor generic-icon filtering.

### 2. Isolated FFI Boundary & Cancellation Design (`src/macos_ql_thumb.rs`)
- **Choice**: Encapsulate all `QLThumbnailGenerator` and `CoreGraphics` calls in `src/macos_ql_thumb.rs` with localized `#[expect(unsafe_code)]`, exposing a small safe Rust API:
  - `ThumbnailPixels { width: u32, height: u32, rgba: Vec<u8> }`
  - `ThumbnailCancelHandle` (or `Arc<ThumbnailCancelSlot>` storing an `Option<Retained<QLThumbnailGenerationRequest>>` behind a `Mutex` + `AtomicBool` cancelled flag)
  - `generate_thumbnail(path: &Path, max_pt: f64, scale: f64, timeout: Duration, cancel: &ThumbnailCancelHandle) -> Option<ThumbnailPixels>`
- **Request parameters**:
  - `QLThumbnailGenerationRequest::initWithFileAtURL_size_scale_representationTypes` with `size = CGSize { width: 960.0, height: 960.0 }`, `scale = 2.0` (max 1920 px edge, aligned with `IMAGE_PREVIEW_MAX_PT` and `PDF_PREVIEW_MAX_EDGE_PX`), and `representationTypes = QLThumbnailGenerationRequestRepresentationTypes::Thumbnail` (`1 << 2`) **only**.
  - `request.setIconMode(false)` so macOS generates raw undecorated content thumbnails without curled-corner/frame chrome.
  - Passing `Thumbnail` only (without `Icon`) ensures macOS does not return generic system file icons when no real content preview exists.
- **Synchronization & cancellation**:
  - Invoke `generateBestRepresentationForRequest_completionHandler` using a `block2::RcBlock` that delivers the `CGImage` conversion result (or `None`) over a one-shot `std::sync::mpsc::sync_channel(1)` and wakes the worker.
  - Before dispatching, register the `Retained<QLThumbnailGenerationRequest>` in the shared cancel slot (or bail immediately if already cancelled).
  - Calling `cancel()` from the UI thread sets the cancelled flag and calls `QLThumbnailGenerator::sharedGenerator().cancelRequest(&req)` directly so the out-of-process macOS XPC thumbnailer aborts work promptly.
  - Wait on `rx.recv_timeout(Duration::from_secs(3))`; on timeout or cancellation, invoke `cancelRequest(&req)` and return `None`.
- **Pixel conversion (`CGImage` -> straight-alpha sRGB RGBA8)**:
  - Inspect `CGImage::width` / `CGImage::height`, clamp/validate non-zero dimensions within `<= 4096 px` per edge (matching Rune's image ceiling) to guard against anomalous provider output.
  - Draw into an sRGB `CGBitmapContext` with `kCGImageAlphaPremultipliedLast | kCGBitmapByteOrder32Big`, then un-premultiply pixels whose alpha is `1..=254` into straight-alpha RGBA8 expected by `ImageCache::rgba` (matching `rune-image`'s PDF rasterizer contract).

### 3. Progressive Two-Stage Loading & State Model
- **Choice**: Keep `preview_loader` (`Latest<PreviewOutcome>`) strictly fast for metadata files and introduce a dedicated thumbnail job slot on `AppState` (parallel to `preview_size_job` for directories):
  - `PreviewOutcome` carries an eligibility flag on `PreviewPayload::Metadata { meta, thumbnail_eligible: bool }` (or a `MetadataPreview::thumbnail` field initialized to `None` plus an eligibility marker).
  - `thumbnail_eligible` is `true` **only** for `EntryKind::File` outcomes produced by:
    1. `PreviewKind::Metadata` whose extension is not in the non-thumbnailable skip-list, OR
    2. `rich.rs` binary/non-UTF-8 sniffing fallback for unknown extensions (excluding files whose extension is in the skip-list).
  - `thumbnail_eligible` is `false` for directories, `..`, `.app` bundles, skip-listed binary/system extensions, and all native-preview error fallbacks (corrupt image/ZIP/media, oversized/invalid PDF).
  - When `apply_preview_outcome` receives `thumbnail_eligible == true` (and `self.waker.is_some()`), it renders the metadata card immediately and spawns a cancellable background job (using `rune::Latest` or a generational worker channel + `ThumbnailCancelHandle`, matching `preview_size_job` / `pdf_page_loader`).
  - When the thumbnail result arrives for the matching `(source_path, generation)`, `AppState::apply_thumbnail_outcome` uploads pixels via `ImageCache::rgba(w, h, rgba)` and stores `ThumbnailPreview { image, status }` on `MetadataPreview` (or upgrades `PreviewContent::Metadata` to hold an optional `ThumbnailAttachment`).
  - Keeping the thumbnail attached to `MetadataPreview` (rather than replacing it with a separate `PreviewContent::Image` variant) cleanly preserves the hybrid UI structure, guarantees zero regression for non-thumbnail metadata paths, and lets `poll_image_readiness` handle `Image` readiness in one place.
- **No loading flicker**: While the thumbnail job is running, the metadata card renders cleanly without a spinner; if a thumbnail arrives, the hybrid layout appears seamlessly; if none arrives or it times out, nothing flashes or changes.
- **Teardown & Standby**: `teardown_preview_resources()` cancels the active `ThumbnailCancelHandle` (triggering `cancelRequest:`), bumps the thumbnail job generation, and drops the `PreviewState` (releasing the `Image` handle). Because `close_preview`, `refresh_preview_for_active`, and window-close standby (`⌘W`) all call `teardown_preview_resources()`, lifecycle cleanup is uniform and leak-free.

### 4. Hybrid Preview Layout (`src/ui/preview.rs`)
- **Choice**: When `MetadataPreview` has a ready `ThumbnailPreview`, render a vertical two-section layout inside the preview body:
  - **Top stage** (`grow(1.0)`, `min_h(160.0)`): centered, aspect-fitted thumbnail canvas (`pixels_fit(..., SurfaceFit::Fit)`) inside a subtle framed container (`preview_card_bg` / `border_subtle`, rounded corners) so light documents and transparent artwork both sit cleanly on dark surfaces.
  - **Bottom compact metadata strip** (`shrink(0.0)`, separated by a hairline border): concise `Kind`, `Size`, `Modified`, and `Location` rows plus a muted one-line hint (`Quick Look thumbnail — press Return to open with the default macOS app.`), omitting redundant large header duplication since `Quick Look: <name>` is already in the preview header.
  - When no thumbnail is present (initial load, ineligible, or fallback), render the existing centered `quick-look-metadata-card` unchanged.
- **Headless verification**: Add a deterministic `quick-look-thumbnail` scene in `src/scenes.rs` using a synthesized in-memory RGBA image uploaded via `ImageCache::rgba` so `--snap` / `--tree` and headless UI tests verify the hybrid layout without depending on external files or macOS XPC thumbnail providers in CI.

### 5. Skip-List and Extended `kind_label` Classification (`src/preview/classify.rs`)
- **Skip-list** (never call `QLThumbnailGenerator`):
  - `.DS_Store`
  - Object/binary/runtime artifacts: `wasm`, `o`, `a`, `dylib`, `so`, `exe`, `dll`, `bin`, `class`, `jar`
  - Disk/installer images & databases: `dmg`, `pkg`, `sqlite`, `sqlite3`, `db`
  - Unsupported compressed archives: `tar`, `gz`, `tgz`, `bz2`, `xz`, `zst`, `7z`, `rar`
- **Additional `kind_label` entries** (classified as `PreviewKind::Metadata` with `thumbnail_eligible = true`):
  - Office: `doc`/`docx` (`Word document`), `xls`/`xlsx` (`Excel spreadsheet`), `ppt`/`pptx` (`PowerPoint presentation`)
  - iWork / OpenDocument / e-books / rich text: `pages` (`Pages document`), `numbers` (`Numbers spreadsheet`), `key` (`Keynote presentation`), `odt`/`ods`/`odp` (`OpenDocument file`), `rtf` (`Rich Text document`), `epub` (`EPUB e-book`)
  - Modern/pro image & design formats: `heic`/`heif` (`HEIF image`), `avif` (`AVIF image`), `tif`/`tiff` (`TIFF image`), `psd` (`Photoshop document`), `ai` (`Illustrator document`), `eps` (`EPS document`), `dng`/`cr2`/`cr3`/`nef`/`arw`/`raf`/`orf`/`rw2` (`RAW image`)
  - 3D models: `usdz` (`USDZ 3D model`), `obj` (`3D model`)
  - Fonts (`ttf`, `otf`, `woff`, `woff2`): remain `Font file` and are thumbnail-eligible so macOS renders font specimen previews when available.

## Risks / Trade-offs

- **[Slow or hanging third-party `QLThumbnailProvider` extension]** → Mitigation: Run completely off the UI thread, show metadata immediately, enforce a 3-second timeout, and call `cancelRequest:` on timeout, cursor movement, preview close, or `⌘W` standby. Limit concurrency to one active thumbnail request at a time (superseding prior requests on navigation).
- **[Headless / CI environment differences for `QLThumbnailGenerator` XPC]** → Mitigation: Keep `macos_ql_thumb` unit tests resilient (test skip-list, cancellation, non-existent/empty file `None` handling, and RGBA un-premultiply conversion deterministically; gate or tolerate OS-generated thumbnail assertions when a provider is unavailable in headless CI), and test the hybrid UI deterministically via an injected RGBA scene in `src/scenes.rs` and `src/ui/tests.rs`.
- **[Dark-on-transparent thumbnails (e.g., font specimens or black-line artwork) on dark preview background]** → Mitigation: Preserve straight-alpha RGBA8 and render the thumbnail canvas over a balanced surface tone (or verify visually via `--snap` during implementation) so both opaque white document pages and transparent graphics stay legible.
- **[Unusually large `CGImage` returned by a misbehaving third-party provider]** → Mitigation: Validate/cap rasterized output dimensions (`<= 1920 px` longer edge in the `CGBitmapContext` draw step, scaling down if a provider ignores the requested size) so RGBA allocation stays strictly bounded (<= ~15 MiB worst case, typically 1–4 MiB).
- **[`objc2` minor/major drift with `trash` / `notify`]** → Mitigation: Pin compatible semver ranges (`0.6` / `0.3`) matching `Cargo.lock` and verify `cargo tree -d` shows no duplicate `objc2*` versions.
