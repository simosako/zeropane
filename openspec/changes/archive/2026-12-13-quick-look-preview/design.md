# Design

## Context

Change 1 (`bootstrap-dual-pane-shell`) established the dark dual-pane Rune workspace (`src/main.rs`, `src/app.rs`, `src/pane.rs`, `src/fs.rs`, `src/theme.rs`, `src/ui.rs`) with independent `PaneState` values for left and right panes, off-thread directory loading, and virtualized row rendering. See `proposal.md` for motivation and `specs/quick-look-preview/spec.md` for behavioral contracts.

Key constraints shaping this design:
- **macOS-only, `#![forbid(unsafe_code)]`**: Pure Rust on top of Rune's native Metal runtime with no cross-platform shims or `unsafe` blocks.
- **Lightweight resource discipline**: Bounded file reads, bounded image resolutions, O(visible lines) rendering for code previews, prompt payload release on close/switch, and zero idle CPU/GPU redraws (`at-rest frames 0`).
- **Rune API alignment**: Uses Rune's built-in `Latest<T>`, `ImageCache`, `SurfaceFit::Fit`, `rich` + `Span`, `TextStyle::mono()`, and `virtual_rows`, plus `rune-highlights` pinned to the exact same Rune Git commit (`cfb58d28f7ac4e3633835bc3104ff0ae0c290b81`).

## Goals / Non-Goals

**Goals:**
- Provide instant, non-blocking opposite-pane Quick Look preview toggled with `Space` and dismissed with `Space`, `Escape`, `[Space] Close Preview`, or `Tab` pane switching.
- Keep the opposite pane's `PaneState` (cwd, entries, selection, scroll offset) untouched in memory while shadowed by Quick Look, and restore its scroll position cleanly on close.
- Deliver crisp syntax-highlighted text/code previews, aspect-fitted scaled image previews, and informative metadata fallback previews matching `design/mock.jpg`.
- Maintain strict memory caps (256 KiB text read cap, 1,024-byte per-line render cap, first-frame-only display-scaled image decode) and zero idle polling.

**Non-Goals:**
- PDF, audio, video, Markdown rich-HTML rendering, or macOS QuickLook framework thumbnails (deferred to Change 4+).
- Editing, text selection/copying inside the preview pane, or inline search inside previews.
- Caching previously previewed files in an LRU across selections (single active preview keeps resident memory minimal).

## Decisions

### 1. Preview State Separation & Non-Destructive Pane Shadowing
- **Decision**: Add `preview: Option<PreviewState>` on `AppState` (storing `target_pane: PaneSide`, `source_path: PathBuf`, `entry_name: String`, `entry_kind: EntryKind`, `file_size: Option<u64>`, `content: PreviewContent`, `revision: u64`, and `scroll_key`). Keep `AppState.left` and `AppState.right` completely unmodified while preview is open.
- **Why**: When `pane_shell` in `src/ui.rs` renders `side`, if `state.preview.as_ref().is_some_and(|p| p.target_pane == side)`, it replaces the entire pane interior (both `pane_header` and `pane_body`) with the Quick Look surface (matching `design/mock.jpg`, where `Quick Look: main.rs` replaces the right pane's directory header and file list). When `state.preview` returns to `None`, `pane_shell` immediately renders the preserved `PaneState`, and `close_preview(tx)` restores its saved `scroll_y` via `tx.scroll_to_instant(target.scroll_key(), 0.0, saved_y)`.
- **Alternative considered**: Embedding preview mode inside `PaneState` as an enum variant replacing `entries`. Rejected because it would force re-reading the opposite directory on close or duplicating scroll/selection state.

### 2. Async Loading & Debouncing with `rune::Latest<PreviewOutcome>`
- **Decision**: Use two `rune::Latest<PreviewOutcome>` instances or a single `Latest<PreviewOutcome>` configured with a short debounce (`40 ms`) for cursor traversal, paired with `AppSpec::setup` (attaching the `Waker` to both `Latest` and `ImageCache`) and `AppSpec::poll` (draining `take()` and returning `true` only when a result landed or an active `Image` transitioned out of pending).
  - On initial `Space` open or explicit row click, call `request` via a zero-debounce `Latest` (or set immediate request on `Latest::default()` while cursor key movement uses a `40 ms` debounced path — simpler: keep one `Latest<PreviewOutcome>` with `35 ms` debounce or cancel+dispatch immediately when opening and debounced when moving; actually, `Latest` has a single `debounce` per instance, so `PreviewPipeline` can hold a single `Latest<PreviewOutcome>` with `35 ms` debounce, which is imperceptible on open and coalesces held-key repeats cleanly!).
  - Wait: even better, on `Space` open, `35 ms` feels near-instant (~2 frames at 60 Hz) while coalescing rapid `ArrowDown` key repeats so only the final resting item performs filesystem I/O and syntax highlighting.
  - Because `Latest` discards superseded jobs automatically and `poll` returns `false` when nothing landed, idle CPU stays at zero.
- **Alternative considered**: Spawning ad-hoc `rune::task::spawn` threads per cursor step with manual generation counters (as used for directory loads). Rejected because cursor scrubbing with held arrow keys benefits directly from `Latest`'s built-in debounce and bounded 4-thread shared pool.

### 3. Syntax Highlighting via `rune-highlights` (Pinned to Same Rune Rev)
- **Decision**: Add `rune-highlights` from the exact same Rune Git repo and `rev`. Run `rune_highlights::Highlighter::new()` inside the `Latest` worker closure (dropped after returning so zero linear-memory pages stay resident between previews!).
- **Language & Kind Mapping**:
  - Map file extensions and well-known filenames (`Cargo.lock`, `Makefile`, `Dockerfile`, `.zshrc`, `.bashrc`, `.gitignore`, etc.) to `(Lang, &'static str)` kind labels (e.g., `"rs"` → `(Lang::from_name("rust"), "Rust source file")`).
  - Unknown extensions that pass UTF-8 / non-NUL checks render as `Lang::PLAIN` (`"Plain text"`).
  - Map `rune_highlights::Token::name()` prefixes (`keyword`, `string`, `comment`, `function`, `type`, `number`/`boolean`/`constant`, `attribute`/`preproc`, `property`/`variable.parameter`, `operator`/`punctuation`, `tag`, `diff.plus`/`diff.minus`) to a curated dark syntax palette in `src/theme.rs` modeled on `design/mock.jpg` (violet keywords, warm amber types/constants, cyan strings, soft blue functions, muted gray comments).
- **Alternatives considered**:
  - `syntect`: Pulls in heavy regex/Oniguruma or fancy-regex crates and large serialized syntax dumps (several MB in binary & RAM).
  - `tree-sitter`: Adds C/C++ build dependencies and dozens of grammar crates.
  - `rune-highlights`: Zero `unsafe`, single runtime dep (`unicode-ident`), 80 native Rust lexers compiled from Pierre's Highlights, <0.6 ms per 1,000 lines, 0 resident bytes after drop.

### 4. Bounded Text Reading & Virtualized Code Line Rendering
- **Decision**:
  - Read at most `TEXT_PREVIEW_MAX_BYTES = 256 * 1024` (256 KiB) from disk using `File::open` + `Read::take(TEXT_PREVIEW_MAX_BYTES + 1)`. If `len > TEXT_PREVIEW_MAX_BYTES`, mark `truncated = true`, truncate to `TEXT_PREVIEW_MAX_BYTES`, and trim up to 3 trailing bytes if they fall inside a split UTF-8 codepoint.
  - Reject as binary if any byte in the prefix (first 8 KiB) is `0x00` or if UTF-8 decoding fails → route to `Metadata` fallback with kind `"Binary file"`.
  - Split highlighted output into `Vec<HighlightedLine>` (where each line stores `text: String` and `spans: Vec<Span>`, with `\t` expanded to 4 spaces and individual lines capped at `MAX_LINE_BYTES = 1024` on a char boundary with `…` suffix so minified single-line files never stall text shaping).
  - Render code lines using `El::virtual_rows_key_with` at fixed monospace row height (`CODE_LINE_HEIGHT = 20.0` pt) inside a vertical `ScrollSpec::default()` container, passing `rich(line.text.as_str(), line.spans.clone()).font(theme::FONT_CODE).color(p.code_text)`.
- **Why**: Virtualization ensures a 5,000-line file shapes only the ~30 visible rows on screen, keeping frame time sub-millisecond and memory bounded.

### 5. Scaled Image Previews via `ImageCache`
- **Decision**:
  - Classify extensions `png`, `jpg`, `jpeg`, `gif`, `webp`, `bmp`, `ico`, `svg`, `svgz` (case-insensitive) as image candidates.
  - Hold `image_cache: Option<ImageCache>` on `AppState`, initialized in `AppSpec::setup` with the window `Waker`.
  - Request images using `cache.file_scaled_with_limits(&path, IMAGE_PREVIEW_MAX_PT, scale, ImageLimits::new().with_first_frame_only(true))` where `IMAGE_PREVIEW_MAX_PT = 960.0`.
  - Render using `el().w_full().grow(1.0).pixels_fit(image.pixels(), SurfaceFit::Fit)`.
  - Track image resolution status (`pending` → `ready([w, h])` or `error(msg)`): because `ImageCache` wakes the app via `Waker` when background decoding finishes, `poll` checks if an active image preview's `is_ready()` or `error()` changed since the last observed state and returns `true` once so the header updates with pixel dimensions (e.g., `1200 × 800 px`) or transitions to the error fallback card without polling at idle.
  - Dropping `PreviewContent::Image` on close or selection change drops the `Image` handle so `ImageCache` can evict unused textures.
- **Alternative considered**: Loading full-resolution images with `ImageCache::file`. Rejected because a 24 MP camera JPEG would allocate ~96 MB of RGBA + mips needlessly for a half-window pane.

### 6. Metadata Fallback & POSIX Permissions (Pure `std`)
- **Decision**: For directories, `.app` bundles, `..`, binaries, unreadable files, and unsupported file extensions, gather metadata off-thread using `std::fs::symlink_metadata` / `std::fs::metadata` + `std::os::unix::fs::PermissionsExt` (macOS-only, zero extra crates) to format POSIX permissions (`rwxr-xr-x (0755)`), kind label, exact byte size (or bounded item count up to `1000+` for readable directories so huge directories never stall preview), modified timestamp, and `~`-abbreviated path.

### 7. Keyboard & Pointer Interactions
- `Space` (`Key::Text(s) if s == " "` with no modifiers): toggles Quick Look on/off for the active pane's selected entry.
- `Escape` (no modifiers): closes Quick Look if open; otherwise unclaimed.
- `Tab` (no modifiers): if Quick Look is open, closes it first (restoring the opposite pane's scroll offset) and then switches active focus to the opposite pane.
- `[Space] Close Preview` button in the preview header: calls `close_preview(tx)`.
- Clicking inside the preview pane body does NOT switch active focus or close Quick Look (allowing smooth scrolling or reading without accidentally dismissing it).
- Clicking a row in the active pane selects it and immediately refreshes Quick Look (double-clicking still opens directories/files normally; if navigating into a directory, Quick Look refreshes when the new directory finishes loading).
- All macOS standard shortcuts (`⌘Q`, `⌘W`, `⌘M`, `⌘H`) remain unclaimed in `on_key_capture`.

## Risks / Trade-offs

- **[Risk] `ImageCache` decode completion waking view without state mutation** → `ImageCache`'s `Waker` triggers a `poll` pass; storing `last_observed: ImageStatus` (`Pending` | `Ready([u32; 2])` | `Error`) inside `PreviewContent::Image` and updating it inside `AppSpec::poll` guarantees the header dimensions and error fallback render exactly once when decode settles, then returns `false` for zero idle frames.
- **[Risk] Huge single-line minified files (e.g., 256 KiB JSON on 1 line)** → Capping each rendered line at `1024` UTF-8 bytes with a `…` truncation marker prevents Parley from shaping giant single lines while preserving responsiveness.
- **[Risk] Large directory item-count scan in metadata fallback** → Cap directory entry counting at `1_000` entries during metadata preview (`"1,000+ items"`) so previewing `/usr/bin` or `node_modules` finishes in under a millisecond.
- **[Risk] Headless deterministic verification for images & async `Latest`** → Provide deterministic `AppState` helpers and headless `AppSpec::scenes` (`preview-code`, `preview-image`, `preview-metadata`) that populate pre-built code/metadata previews and `ImageCache::rgba` (with `.wait()`) so `--snap`, `--tree`, and `cargo test` run 100% deterministically without disk flakiness or timing races.
