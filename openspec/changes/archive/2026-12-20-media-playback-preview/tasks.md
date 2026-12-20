# Tasks

## 1. Media Classification, Off-Thread Probing & Models (`src/preview.rs`)

- [x] 1.1 Route native AVFoundation video extensions (`.mp4`, `.mov`, `.m4v`) to `PreviewKind::Video` and native audio extensions (`.mp3`, `.m4a`, `.wav`, `.aac`, `.aif`, `.aiff`, `.flac`, `.caf`) to `PreviewKind::Audio` (case-insensitively), keeping unsupported containers (`.mkv`, `.avi`, `.webm`, `.ogv`, `.ogg`, `.oga`, `.opus`) on `PreviewKind::Metadata`; verify with unit tests covering classification and case-insensitivity.
- [x] 1.2 Add `MediaKind` (`Video` / `Audio`), `MediaLoaded`, `MediaPreview` (supporting `player: Option<Player>`, `scene_poster: Option<Image>`, probed `duration`, `natural_size`, `has_sound`, `scrub_target`, and cached poll snapshot fields), `PreviewPayload::Media`, `PreviewContent::Media`, `format_media_duration` (`M:SS` / `H:MM:SS`), and subtitle formatting (`W × H` + duration for video; duration for audio); verify with unit tests for duration and subtitle formatting.
- [x] 1.3 Implement off-thread `load_media_preview` using `rune::probe_media` inside `load_preview`, routing audio-only `.mp4`/`.mov`/`.m4v` files to `MediaKind::Audio` and falling back to `PreviewPayload::Metadata` with a concise error note on corrupt, empty, unreadable, or zero-track files; verify with unit tests using a synthesized temporary valid `.wav` file and corrupt/empty `.mp4` and `.mp3` files.

## 2. Player Lifecycle, Playback Controls & Polling (`src/app.rs`)

- [x] 2.1 Retain `waker: Option<Waker>` in `AppState::setup` and instantiate paused `Player::file` (unmuted when `has_sound`) or `Player::audio` with `player.set_waker(waker)` when applying `PreviewPayload::Media`, without starting playback automatically; verify with unit tests that newly opened media previews start paused with zero audio/playback activity.
- [x] 2.2 Implement `stop_active_media` (pausing and releasing any active `Player`) and wire it into `close_preview`, `refresh_preview_for_active`, `set_active_pane`, and `apply_preview_outcome`; verify with unit tests that closing Quick Look or switching targets pauses and drops the active `Player`.
- [x] 2.3 Implement media transport methods (`has_media_preview`, `media_toggle_play`, `media_seek_relative`, `media_scrub`, `media_toggle_mute`) and wire active-only progress polling in `AppState::poll` (`tx.wake_after(50 ms)` strictly while `is_playing() || is_seeking()`, zero wakeups when paused, settled, ended, or failed); verify with unit tests covering play/pause, relative seek clamping, scrubbing (`done=false` vs `done=true`), mute toggling, and zero idle redraws when paused.
- [x] 2.4 Wire non-conflicting keyboard transport in `AppState::on_key_capture` (`⇧Space` for Play/Pause, unmodified `ArrowLeft`/`ArrowRight` for `-5s`/`+5s`), strictly guarded by `tx.text_focused()`, `pending_conflict`, and `bookmarks_popover` while preserving unmodified `Space` and `Escape` for closing Quick Look; verify with unit tests covering key dispatch and editor/overlay guards.

## 3. Video & Audio Preview UI (`src/ui.rs`)

- [x] 3.1 Implement `preview_media_body` in `src/ui.rs` with: (a) aspect-fitted video stage (`El::video(&player, SurfaceFit::Fit)` or deterministic `scene_poster` image) that toggles Play/Pause on click, (b) clean audio preview card displaying file icon, title, and metadata, (c) shared compact transport bar (`Play/Pause/Replay`, `-5s`, `+5s`, `rune_kit_core::Slider` scrubber, `MM:SS / MM:SS` readout, and `Mute` / `No audio` toggle), and (d) automatic fallback to `preview_metadata_body` when `PlayerState::Failed(err)` is observed; ensure `Wrap` remains hidden in the header for media previews. Verify layout and controls via unit and headless UI tests.

## 4. Headless Scenes & Full Verification (`src/main.rs`)

- [x] 4.1 Add deterministic headless scenes `preview-video` and `preview-audio` in `src/main.rs` (zero binary assets committed to Git) and inspect both via `cargo run -- --scene preview-video --tree ... --snap ...` and `cargo run -- --scene preview-audio --tree ... --snap ...`, confirming clean rendering and `at-rest frames 0`.
- [x] 4.2 Run full quality gates (`cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`), confirm `Cargo.toml` and `Cargo.lock` remain unchanged, and refresh the local CodeGraph index (`codegraph sync`).

## Workflow follow-up

- Review visual snapshots with the user and archive `media-playback-preview` (`openspec-archive-change`) once verified.
