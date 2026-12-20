# Design

## Context

See `proposal.md` for motivation and scope.

zeropane already depends on `rune-kit-core` from the pinned Rune revision (`cfb58d28`) with `default-features = false, features = ["markdown", "syntax"]`. Inside the same pinned Rune workspace:
- `rune-kit-core` already compiles `diff` (`DiffState`, `DiffView`, `diff::parse`) unconditionally.
- Enabling `mermaid` on `rune-kit-core` adds only workspace-internal `rune-mermaid` (which depends only on `rune` and `procwatch` — zero external crates) and automatically enables native ```` ```mermaid ```` rendering inside `rune_kit_core::Markdown` as well as `rune_kit_core::mermaid::try_render`.
- Enabling `ansi-log` on `rune-kit-core` adds zero crates and exposes `AnsiLog` and virtualized `LogView`.

Constraints:
- macOS only; `#![forbid(unsafe_code)]`; zero new third-party crates.
- All file I/O and parsing stay off the UI thread under the existing 256 KiB (`TEXT_PREVIEW_MAX_BYTES`) cap.
- Never panic in view getter closures (`DiffView::new` / `LogView::new`) when preview state transitions or closes.
- Maintain zero idle redraws when settled and release buffers promptly on close/switch.

## Goals / Non-Goals

**Goals:**
- Render ```` ```mermaid ```` blocks inside Markdown and standalone `.mmd` / `.mermaid` files as native Rune diagrams with a `Source` / `Rendered` header toggle and safe fallback on parse error.
- Render `.diff` / `.patch` files in a virtualized Unified/Split `DiffView` synced with `preview_wrap` (`⌥Z`), showing file/line stats in the subtitle.
- Render `.ansi` / `.ans` files and ANSI-escaped UTF-8 `.log` / plain-text files in a virtualized `LogView` synced with `preview_wrap` (`⌥Z`).

**Non-Goals:**
- Interactive editing inside `DiffView`, line commenting/annotations, or invoking external `git diff` commands.
- Live streaming / tailing (`tail -f`) of log files or full interactive PTY terminal emulation.
- Lightbox zoom/pan overlays or exporting Mermaid diagrams to SVG/PNG files.

## Decisions

### 1. Panic-free ownership of `DiffState` and `AnsiLog` on `AppState`
- **Decision**: Follow zeropane's established pattern for `TextEdit` fields (`path_jump_edit`, `rename_edit`, etc.) by storing `pub diff_preview_state: DiffState` and `pub ansi_log_state: AnsiLog` directly on `AppState`, while lightweight metadata structs (`DiffPreviewMeta`, `AnsiLogPreviewMeta`) live inside `PreviewContent::Diff` and `PreviewContent::AnsiLog`.
- **Rationale**: `DiffView::new(|s: &AppState| &s.diff_preview_state, |s: &mut AppState| &mut s.diff_preview_state)` and `LogView::new(|s: &AppState| &s.ansi_log_state)` require direct `&T` / `&mut T` getters rather than `Option<&T>`. Owning empty default instances on `AppState` guarantees view closures never panic across frame boundaries, while clearing them (`diff_preview_state.set_files(Vec::new())` and `ansi_log_state.clear()`) on `close_preview`, `set_active_pane`, and `refresh_preview_for_active` ensures zero retained file memory when inactive.
- **Alternative considered**: Storing `DiffState` / `AnsiLog` inside `PreviewContent` and unwrapping inside view closures. Rejected because Rune's event/memo lifecycle can invoke state getters during teardown or transition, risking panics.

### 2. Off-thread parsing with `read_bounded_utf8_text` reuse
- **Decision**: Reuse `read_bounded_utf8_text` (256 KiB cap, NUL sniff, UTF-8 boundary trimming, binary metadata fallback) across all three preview loaders:
  - **Mermaid (`.mmd`, `.mermaid`)**: Read bounded UTF-8 into `Arc<str>` (`MermaidLoaded`). Rendering runs in `ui.rs` via `rune_kit_core::mermaid::try_render(&src, &style)` (or falls back to raw source + concise error banner on `Err`). Lazy `source_cache: Option<TextPreview>` mirrors `MarkdownPreview::ensure_source_cache` so toggling to `Source` costs nothing until requested.
  - **Diff (`.diff`, `.patch`)**: Read bounded UTF-8, run `rune_kit_core::diff::parse(&source)` off the UI thread. If `files.is_empty()` (e.g., empty or non-diff text), fall back cleanly to `highlight_text_source(&source, Lang::from_name("diff")..., ...)` returning `PreviewPayload::Text`. Otherwise compute `(file_count, additions, deletions)` and return `PreviewPayload::Diff(Box<DiffLoaded>)`. On `apply_preview_outcome`, load `files` into `self.diff_preview_state`, apply `self.diff_preview_state.set_mode(DiffMode::Unified)` and `self.diff_preview_state.set_wrap(self.preview_wrap)`.
  - **ANSI Log**: Add `contains_ansi_csi(source: &str) -> bool` checking for `\x1b[` (`ESC [`). Route `.ansi` / `.ans` unconditionally to `load_ansi_log_preview`, and in `load_text_or_binary_preview` when `lang == Lang::PLAIN` and `contains_ansi_csi(&source)` is true, parse via `AnsiLog::parse(&source)` off the UI thread and return `PreviewPayload::AnsiLog(Box<AnsiLogLoaded>)` (with kind label `"ANSI log"`). Plain `.log` / `.txt` files without `\x1b[` stay untouched on `PreviewPayload::Text`.
- **Rationale**: Keeps I/O and parsing strictly off the UI thread, reuses the battle-tested 256 KiB + binary fallback logic, and ensures zero overhead for ordinary non-ANSI logs.
- **Alternative considered**: Parsing every `.log` file through `AnsiLog` even when plain. Rejected because plain `.log` files do not need `AnsiLog` structures and keeping them on `TextPreview` preserves identical performance and styling.

### 3. Shared `Kit` dark styling and consistent header toggles
- **Decision**: Build a small helper `zeropane_kit() -> Kit` (`Kit::neutral(true)` adjusted to match zeropane's dark palette surface/border/text tokens if needed) for `DiffView::build` and `LogView::build`.
  - **Mermaid header**: Reuses the exact `Source` / `Rendered` compact button pattern (`quick-look-mermaid-mode` or shared toggle handler) and shows `Wrap` only in `Source` mode.
  - **Diff header**: Adds a compact `Split` / `Unified` mode button (`quick-look-diff-mode`) beside `Wrap` and `[Space] Close Preview`. Toggling `Wrap` (`⌥Z` or button) calls `self.diff_preview_state.set_wrap(self.preview_wrap)` so `DiffView` updates immediately.
  - **ANSI Log header**: Shows `Wrap` beside `[Space] Close Preview`; `LogView` reads `.wrap(preview_wrap).wrap_anywhere(preview_wrap)`.
  - **Subtitle**: For `PreviewContent::Diff(meta)`, appends `{file_count} file(s) • +{added} −{removed}` (e.g., `2 files • +14 −6`).

### 4. Deterministic headless scenes for all three preview types
- **Decision**: Add `preview-mermaid`, `preview-diff`, and `preview-ansi-log` scenes to `src/main.rs` and verify each with Rune `--tree` and `--snap`, confirming visual layout and `at-rest frames 0`.

## Risks / Trade-offs

- **[Risk] Truncating a > 256 KiB `.diff` mid-hunk could produce a partial last hunk** → **Mitigation**: `rune_kit_core::diff::parse` tolerates truncated unified diffs gracefully without panicking, and the truncation banner clearly informs the user that only the first 256 KiB is shown.
- **[Risk] Very wide Mermaid diagrams could clip in a narrow opposite preview pane** → **Mitigation**: Wrap the rendered Mermaid diagram card inside a vertically and horizontally scrollable viewport (`scroll_xy()`) with clean padding so wide flowcharts or sequence diagrams remain fully inspectable.
- **[Risk] Switching between `DiffView` and another preview could leave stale scroll or state if not cleared** → **Mitigation**: Clear `diff_preview_state.set_files(Vec::new())` and `ansi_log_state.clear()` inside a single helper `clear_aux_preview_states()` called by `close_preview`, `refresh_preview_for_active`, `set_active_pane`, and before applying any new preview outcome.
