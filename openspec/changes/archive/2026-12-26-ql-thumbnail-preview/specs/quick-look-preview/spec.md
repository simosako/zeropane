## ADDED Requirements

### Requirement: Progressive macOS Quick Look thumbnail preview for unsupported regular files
For eligible regular files that fall back to metadata because they are unsupported by built-in native previewers, Quick Look SHALL immediately render the structured metadata card and asynchronously request a bounded content-only macOS Quick Look thumbnail off the UI thread, upgrading the preview to a hybrid thumbnail-plus-metadata layout when a content thumbnail is returned.

#### Scenario: Eligible unsupported file displays metadata immediately and upgrades to hybrid thumbnail view
- **WHEN** the user opens Quick Look on an eligible unsupported regular file (such as a `.docx`, `.pptx`, `.xlsx`, `.pages`, `.numbers`, `.key`, `.heic`, `.psd`, `.tiff`, `.rtf`, `.epub`, or a file backed by an installed third-party Quick Look extension)
- **THEN** the preview pane immediately renders the structured metadata card without blocking input or showing a loading spinner, and once macOS returns a content thumbnail off the UI thread, the preview upgrades to a hybrid view displaying the aspect-fitted thumbnail above compact file metadata (`Kind`, `Size`, `Modified`, `Location`, and an open-with-default-app hint)

#### Scenario: Generic file icons are not promoted to thumbnail previews
- **WHEN** macOS cannot produce a real content thumbnail for an eligible regular file and can only provide a generic file-type icon
- **THEN** the preview rejects generic icon representations and retains the clean structured metadata card without visual flicker or error banners

#### Scenario: Thumbnail generation error or timeout retains metadata cleanly
- **WHEN** thumbnail generation fails, returns no image, or exceeds the bounded generation timeout
- **THEN** the application cancels any pending thumbnail request cleanly, does not crash or stall, and leaves the structured metadata card displayed without an alarming error state

#### Scenario: Common unsupported document and image formats show descriptive kind labels
- **WHEN** the user previews common macOS-thumbnailable formats such as `.docx`, `.xlsx`, `.pptx`, `.pages`, `.numbers`, `.key`, `.heic`, `.heif`, `.avif`, `.tiff`, `.psd`, `.rtf`, `.epub`, or camera RAW files
- **THEN** the preview header subtitle and metadata view display a descriptive human-readable kind label for that format

### Requirement: Thumbnail eligibility exclusions and non-blocking cancellation
macOS Quick Look thumbnail generation SHALL apply only to eligible unsupported regular files, SHALL NOT override directories, `.app` bundles, or explicit native-preview error fallbacks, and SHALL cancel in-flight requests cooperatively without retaining an in-app thumbnail cache.

#### Scenario: Directories, parent row, and application bundles are excluded
- **WHEN** the user previews a regular directory, the synthetic `..` parent row, or a macOS `.app` bundle (including directory-backed package formats)
- **THEN** Quick Look renders the existing metadata view (and automatic recursive size calculation for directories and `.app` bundles) without requesting a `QLThumbnailGenerator` thumbnail

#### Scenario: Known non-thumbnailable binary and system files skip thumbnail requests
- **WHEN** the user previews a known non-thumbnailable file type (such as `.DS_Store`, `.o`, `.a`, `.dylib`, `.so`, `.wasm`, `.dmg`, `.pkg`, `.sqlite`, or unsupported archive formats like `.tar`, `.gz`, `.7z`, `.rar`)
- **THEN** Quick Look displays the structured metadata card directly without issuing an unnecessary thumbnail generation request

#### Scenario: Native preview error fallbacks preserve their failure notice
- **WHEN** a file handled by a built-in native previewer falls back to metadata due to an error or size limit (such as a corrupt image, corrupt ZIP, oversized or password-protected PDF, or unplayable media file)
- **THEN** Quick Look retains the metadata card with its specific failure explanation and does not invoke Quick Look thumbnail generation

#### Scenario: Rapid navigation discards stale thumbnails and cancels in-flight requests
- **WHEN** a thumbnail request is in flight and the user moves the selection cursor to another entry, navigates directories, refreshes, closes Quick Look, or closes the window into standby
- **THEN** the in-flight thumbnail request is cancelled immediately, any late result for a superseded path is discarded, and only the currently selected entry can update the preview pane

## MODIFIED Requirements

### Requirement: Idle and memory release discipline for Quick Look
Closing Quick Look or switching preview targets SHALL release previous preview payloads, cancel any in-flight Quick Look size calculations or thumbnail requests, and maintain zero idle polling when settled.

#### Scenario: Closing Quick Look releases preview payload
- **WHEN** the user closes Quick Look preview mode or switches to another entry
- **THEN** any pending background preview, PDF page request, Quick Look directory size calculation, or Quick Look thumbnail request is cancelled, any active media player is paused and dropped immediately (silencing audio and releasing playback sessions), and the active preview text, Markdown parse cache entries, Mermaid source, diff state files, ANSI log buffer, archive listing, PDF document and page image handles, thumbnail image handles, or image handles (including embedded Markdown images) are dropped or cleared promptly

#### Scenario: Settled preview uses zero idle redraws
- **WHEN** a preview has finished loading (including a completed directory size calculation, a completed or settled thumbnail upgrade, or a paused, poster-only, or ended media preview) and no user input or active media playback/seeking is occurring
- **THEN** the application SHALL NOT run periodic polling timers or continuous frame redraws
