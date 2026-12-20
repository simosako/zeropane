# Proposal

## Why

Video and audio files in zeropane currently fall through to the generic binary metadata card in Quick Look, forcing users to launch QuickTime Player or another external app just to inspect a clip or listen to a short recording. Because zeropane already links Rune's native macOS media engine (`rune-media` via AVFoundation and CoreVideo zero-copy `IOSurface`s) and `rune-kit-core`'s `Slider`, adding lightweight, poster-first video and audio playback preview unlocks a core Finder Quick Look workflow with **zero new crate dependencies** and **zero idle CPU/GPU overhead** when paused or settled.

## What Changes

- **Native macOS video Quick Look preview (`.mp4`, `.mov`, `.m4v`)**:
  - Probe container metadata off the UI thread with `rune::probe_media` (`AVURLAsset` with `AVAssetReferenceRestrictions::ForbidAll`) to obtain duration, upright display dimensions, nominal frame rate, and audio track presence before creating a player.
  - Display video aspect-fitted via `El::video(&player, SurfaceFit::Fit)`, starting **paused on the poster frame** (so cursor-following navigation across folders of videos holds no live `AVPlayer` or hardware decoder session and triggers zero idle redraws).
  - Provide compact transport controls below the stage: Play/Pause (also toggled by clicking the video frame or pressing `⇧Space`), `-5s` / `+5s` seek buttons (also `ArrowLeft` / `ArrowRight` when unmodified and no text input or overlay is focused), an interactive scrub slider (`seek_fast` during drag, exact `seek` on release), `MM:SS / MM:SS` time readout, and a Mute/Unmute toggle (disabled as `No audio` when the video has no sound track).
  - Surface video dimensions and duration in the Quick Look subtitle (for example, `4.2 MB • MP4 video • 1920 × 1080 • 0:34`).
- **Native macOS audio Quick Look preview (`.mp3`, `.m4a`, `.wav`, `.aac`, `.aif`, `.aiff`, `.flac`, `.caf`)**:
  - Probe container metadata off the UI thread with `rune::probe_media` and open a headless-safe `rune::Player::audio` starting **paused** (preventing unexpected audio when arrowing through files).
  - Render a clean audio player card showing the file icon, title, duration/format metadata, and the shared compact transport controls (Play/Pause, `-5s` / `+5s`, scrub slider, `MM:SS / MM:SS` readout, and Mute/Unmute).
  - Surface audio duration in the Quick Look subtitle (for example, `3.1 MB • MP3 audio • 3:42`).
- **Graceful fallback & strict lifecycle cleanup**:
  - Unsupported containers without extra demuxers (such as `.mkv`, `.avi`, `.webm`, `.ogv`, `.ogg`, `.oga`, `.opus`) remain on the existing structured metadata view.
  - Corrupt, empty, unreadable, or zero-track media files detected during probing or playback (`PlayerState::Failed`) fall back cleanly to the structured metadata view with a concise error notice instead of crashing.
  - Closing Quick Look, switching active panes, or moving selection to another entry immediately pauses and drops the active `Player` (stopping audio and releasing `AVPlayer` resources) and halts all playback progress wakeups.
  - Keep `Wrap` hidden for media previews, and preserve unmodified `Space` / `Escape` to close Quick Look without interference.

## Capabilities

### New Capabilities

<!-- None: extends the existing quick-look-preview capability. -->

### Modified Capabilities

- `quick-look-preview`: Add native macOS video and audio playback preview requirements (poster-first video and paused-by-default audio with transport/scrub controls, non-conflicting keyboard shortcuts, subtitle duration/dimensions, metadata fallback on unreadable/unsupported media, and immediate player teardown with zero idle redraws when paused or closed).

## Impact

- **Dependencies**: None (`Cargo.toml` and `Cargo.lock` unchanged; `#![forbid(unsafe_code)]` preserved). Reuses already-linked `rune::{MediaInfo, Player, PlayerState, SurfaceFit, probe_media}` and `rune_kit_core::Slider`.
- **Code modules**:
  - `src/preview.rs`: Media extension classification (`PreviewKind::Video`, `PreviewKind::Audio`), off-thread `probe_media` loader, `MediaLoaded` / `MediaPreview` / `MediaKind` models, `format_media_duration`, and subtitle updates.
  - `src/app.rs`: `Player` construction with `Waker` wiring, active playback/seeking progress polling in `poll` (with zero wakeups when paused/ended/settled), transport and seek actions (`media_toggle_play`, `media_seek_to`, `media_seek_relative`, `media_toggle_mute`), immediate pause-and-drop cleanup on close/switch/refresh, and non-conflicting `ArrowLeft` / `ArrowRight` / `⇧Space` routing in `on_key_capture`.
  - `src/ui.rs`: Video stage (`El::video`) and audio card views with shared compact transport bar and `Slider` scrubber, `PlayerState::Failed` fallback to metadata, and header `Wrap` visibility.
  - `src/main.rs`: Deterministic headless scenes (`preview-video`, `preview-audio`) verified via `--tree` and `--snap` with zero at-rest redraws.
- **No breaking changes** to existing Quick Look, dual-pane navigation, or file operation workflows.
