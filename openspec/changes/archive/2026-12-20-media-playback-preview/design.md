# Design

## Context

See `proposal.md` for motivation. zeropane already depends on `rune` (which enables its `media` and `macos-media` features by default, linking `rune-media` backed by AVFoundation and zero-copy `IOSurface` `CVPixelBuffer`s) and `rune-kit-core` (which exports `Slider` without additional feature flags). Currently, `src/preview.rs` routes all video and audio extensions directly into `classify_unsupported_binary_extension` (`PreviewKind::Metadata`).

Key constraints shaping this design:
- **Zero new dependencies** (`Cargo.toml` unchanged) and `#![forbid(unsafe_code)]`.
- **macOS-only** AVFoundation semantics (no cross-platform abstractions; no bundled FFmpeg/Symponia/Opus decoders).
- **Cursor-following Quick Look** updates automatically when the user arrows through files via `Latest` (35 ms debounce), so opening a video or audio preview MUST NOT spawn noisy audio or continuous display-link frame loops until the user explicitly requests playback.
- **Zero idle redraws** at rest (`at-rest frames 0` in headless `--tree` / `--snap` verification).

## Goals / Non-Goals

**Goals:**
- Preview macOS AVFoundation-supported video (`.mp4`, `.mov`, `.m4v`) and audio (`.mp3`, `.m4a`, `.wav`, `.aac`, `.aif`, `.aiff`, `.flac`, `.caf`) natively inside the Quick Look pane.
- Probe container metadata off the UI thread (`rune::probe_media`) before constructing a `Player`, failing over cleanly to structured metadata on unreadable, corrupt, empty, or zero-track files.
- Start both video and audio previews **paused** (video showing its worker-decoded poster frame with no live `AVPlayer` session until played) to keep browsing fast and idle resource usage at zero.
- Provide compact, accessible playback transport controls (Play/Pause, `-5s` / `+5s`, scrub `Slider`, `MM:SS / MM:SS` time readout, Mute/Unmute) plus non-conflicting keyboard shortcuts (`⇧Space`, `ArrowLeft`, `ArrowRight`) that never interfere with `Space` (close Quick Look), type-ahead search, or inline text editors.
- Immediately pause and drop active players on preview close, target switch, or pane switch.

**Non-Goals:**
- Supporting non-AVFoundation containers (`.mkv`, `.avi`, `.webm`, `.ogg`, `.opus`) that would pull third-party demuxers/decoders (`ogg-audio` / `symphonia` / `opuscule`).
- Capturing global macOS hardware media keys (`App::media_keys()`), which could hijack background music apps while browsing files.
- Video editing, filmstrip thumbnail strips (`Thumbnails`), audio waveform rendering (`WaveformBuilder`), Picture-in-Picture, playback speed selectors, or volume sliders beyond a compact Mute toggle — keep Quick Look lightweight and focused.
- Network/URL streaming media (local filesystem files only).

## Decisions

### 1. Off-thread `rune::probe_media` before `Player` creation
- **Choice**: In `src/preview.rs`, classify `.mp4` / `.mov` / `.m4v` as `PreviewKind::Video` and `.mp3` / `.m4a` / `.wav` / `.aac` / `.aif` / `.aiff` / `.flac` / `.caf` as `PreviewKind::Audio`. In `load_preview` (running on `preview_loader`'s background worker after the 35 ms debounce), call `rune::probe_media(path)` and also build `fallback_meta`.
  - On `Ok(info)`: verify the file has either a video track (`info.natural_size.is_some()`) or a playable audio track (`info.has_sound`). Return `PreviewPayload::Media(Box<MediaLoaded>)` with `MediaKind::Video` when `info.natural_size.is_some()` else `MediaKind::Audio` (so audio-only `.mp4`/`.mov`/`.m4v` files render cleanly as audio cards).
  - On `Err(err)` or no playable tracks: return `PreviewPayload::Metadata(fallback_meta_with_note)` directly, never instantiating a `Player`.
- **Rationale**: `probe_media` uses `AVURLAsset` with `AVAssetReferenceRestrictions::ForbidAll` synchronously on the worker thread without creating an `AVPlayer` or decoder session. It validates local files safely, extracts upright dimensions (with rotation applied), duration, frame duration, and audio presence upfront, and guarantees corrupt files never flash a broken video box before falling back.
- **Alternative considered**: Constructing `Player::file` directly on the UI thread and waiting for `PlayerState::Failed`. Rejected because corrupt files would briefly mount an empty video surface and delay fallback until after asynchronous `AVPlayer` initialization.

### 2. Paused-by-default playback & unmuted video on explicit play
- **Choice**: Create `Player::file(&path)` (for video) or `Player::audio(&path)` (for audio) in `apply_preview_outcome` **without calling `play()`**, attach `self.waker` via `player.set_waker(waker)`, and set `player.set_muted(false)` for video clips that report `has_sound == true` (while keeping `muted = true` if `!has_sound`).
- **Rationale**:
  - Starting paused leverages Rune's poster-frame architecture: until `play()` is called, Rune decodes only a single poster frame on a worker thread with **no active `AVPlayer` or hardware decoder session** and **0 idle redraws**. Rapidly arrowing through a directory of movies stays instant and silent.
  - Because playback only starts when the user explicitly clicks Play, clicks the video frame, or presses `⇧Space`, unmuting video by default matches Finder Quick Look expectations (unlike Rune's muted-autoplay web-style default). Users can still toggle Mute at any time.
- **Alternative considered**: Auto-playing videos muted on selection. Rejected because cursor-following Quick Look would spin up `AVPlayer` and display-link 60 Hz redraws on every highlighted video, violating zeropane's near-zero idle CPU/GPU discipline.

### 3. Event-driven `Waker` + active-only `poll` progress wakeups
- **Choice**: Store `waker: Option<Waker>` on `AppState` during `setup(waker)`. Whenever a `MediaPreview` is created in `apply_preview_outcome`, call `player.set_waker(waker.clone())` so state transitions (`Loading -> Ready`, `Playing -> Ended`, `Failed`) wake `poll` immediately with zero polling at rest.
  In `AppState::poll`:
  - Inspect `PreviewContent::Media(media)` (if any).
  - Check `player.state()`, `player.is_playing()`, `player.is_seeking()`, and `player.time()`.
  - **Only** when `playing || seeking` is true, schedule `tx.wake_after(Duration::from_millis(50))` (~20 Hz) to refresh the scrubber position and `MM:SS` readout.
  - Mark `changed = true` only when `state`, `playing`, `seeking`, `muted`, or quantized display position (e.g., `(time - last_time).abs() >= 0.05` or whole-second/progress change) actually differs from `media`'s cached snapshot.
  - When paused, ended, ready (poster), or failed, schedule **no** `wake_after` — returning to strictly 0 idle redraws.
- **Rationale**: Mirrors Rune's own `examples/video-player` pattern while avoiding unnecessary UI rebuilds when nothing changed. `El::video` updates GPU video frames via `NativeSurface` independently of full UI tree rebuilds, while 50 ms polling during active playback keeps the scrubber and timer crisp for both video and audio without 60–120 Hz UI churn.
- **Alternative considered**: Fixed background timer thread or polling every frame unconditionally. Rejected because it breaks zero-idle guarantees.

### 4. Scrubber & transport UI using existing `rune_kit_core::Slider`
- **Choice**: Render a compact, theme-matched transport bar beneath the video stage (or inside the audio card) using:
  - Play / Pause button (`▶ Play` / `❚❚ Pause` / `↺ Replay` when `Ended`).
  - `-5s` and `+5s` step buttons (disabled when duration is unavailable).
  - `rune_kit_core::Slider` configured with `.range(0.0..=duration as f32).control_size(ControlSize::Small).fill()` and `.on_change_tx(|s, val, done, tx| s.media_scrub(f64::from(val), done, tx))`:
    - While dragging (`done == false`): store `media.scrub_target = Some(t)` and call `player.seek_fast(t)` for responsive keyframe preview.
    - On release / keyboard step (`done == true`): clear `media.scrub_target = None` and call `player.seek(t)` for exact landing.
  - Monospace time label (`MM:SS / MM:SS`, or `H:MM:SS` when duration >= 1 hour).
  - Compact Mute toggle (`Mute` / `Muted`, highlighted with active accent border when muted, matching zeropane's fixed-mode toggle convention; disabled as `No audio` when `!has_sound`).
- **Rationale**: Reuses `Slider` already compiled in `rune-kit-core` (with built-in pointer drag, track jump, Escape cancel-restore, and WAI-ARIA slider accessibility) instead of hand-rolling drag math.

### 5. Immediate player teardown helper
- **Choice**: Add a small `stop_active_media(&mut self)` helper called in `close_preview`, `refresh_preview_for_active`, `set_active_pane` (when closing preview), and before replacing `preview.content` in `apply_preview_outcome`:
  - If `PreviewContent::Media(media)` holds `Some(player)`, explicitly call `player.pause()` before dropping `PreviewState` / `PreviewContent`.
- **Rationale**: Calling `player.pause()` synchronously before dropping the `Arc<Shared>` ensures AVFoundation stops audio output immediately even if another handle/surface reference is released slightly later on the next frame teardown.

### 6. Non-conflicting keyboard bindings
- **Choice**: In `AppState::on_key_capture` (already guarded by `tx.text_focused()`, `pending_conflict`, and `bookmarks_popover`):
  - `Key::Text(s) if shift_only && s == " " && self.has_media_preview()` -> `self.media_toggle_play(tx)`
  - `Key::Left if no_mods && self.has_media_preview()` -> `self.media_seek_relative(-5.0, tx)`
  - `Key::Right if no_mods && self.has_media_preview()` -> `self.media_seek_relative(5.0, tx)`
- **Rationale**: Preserves unmodified `Space` and `Escape` for closing Quick Look, preserves unmodified letters for type-ahead filename search, and mirrors Change 1's `ArrowLeft` / `ArrowRight` PDF pagination guard pattern (disjoint preview content variants so PDF and media never conflict).

### 7. Deterministic headless scenes & unit tests without binary repo bloat
- **Choice**:
  - Model `MediaPreview` with `player: Option<Player>` and `scene_poster: Option<Image>` (following `PdfDocumentPreview`'s `doc: Option<Arc<PdfPreview>>` pattern):
    - Real runtime always sets `player: Some(...)` and `scene_poster: None`.
    - `scene_preview_video` constructs a deterministic synthetic RGBA poster frame (`scene_poster: Some(...)`, `player: None`, `duration: Some(94.0)`, `natural_size: Some((1920, 1080))`, `has_sound: true`) so `--tree` / `--snap` render deterministically with zero committed `.mp4` blobs and `at-rest frames 0`.
    - `scene_preview_audio` constructs a tiny in-memory PCM WAV via `MediaStream::from_bytes` + `Player::audio_stream` (or deterministic `MediaPreview::ready_audio`) so `--tree` / `--snap` exercise the real audio preview card with `at-rest frames 0`.
  - Unit tests synthesize valid minimal WAV files in `std::env::temp_dir()` to exercise real `probe_media`, `load_preview`, `Player::audio`, play/pause/seek/mute transitions, and corrupt/empty `.mp4` / `.mp3` metadata fallback end-to-end.

## Risks / Trade-offs

- **[Risk] Unsupported codec inside an `.mp4` or `.mov` container (e.g., AV1 or VP9 on older macOS)** → Mitigation: `probe_media` checks AVFoundation track readability off-thread first; if decoding still fails later during playback (`PlayerState::Failed(err)`), `preview_media_body` renders `preview_metadata_body` with the concise failure note instead of an empty black box.
- **[Risk] Heavy playback redraws if `poll` wakes too aggressively or fails to stop** → Mitigation: `tx.wake_after(50 ms)` is gated strictly on `player.is_playing() || player.is_seeking()`, and `changed` only fires when state or displayed time advances; unit tests and headless `--tree` verify zero idle wakeups when paused or ended.
- **[Risk] Scrubber value fighting live playback time during drag** → Mitigation: While dragging (`done == false`), `media.scrub_target = Some(target)` overrides the displayed slider value and timestamp until release (`done == true`).
- **[Risk] Audio leaking after preview closes or selection moves** → Mitigation: `stop_active_media()` explicitly pauses and drops the `Player` on every close, refresh, and pane-switch path, backed by dedicated unit tests.
