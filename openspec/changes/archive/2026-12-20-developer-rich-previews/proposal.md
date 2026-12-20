# Proposal

## Why

Developers browsing repositories and build outputs frequently inspect Mermaid diagrams (`.mmd`, `.mermaid`, and ` ```mermaid ` blocks inside Markdown), patch/diff files (`.diff`, `.patch`), and ANSI-colored build or test logs (`.log`, `.ansi`). Rune's `rune-kit-core` already includes native GPU-rendered Mermaid diagrams (`rune-mermaid`, zero external crates), a virtualized Unified/Split `DiffView`, and a virtualized ANSI SGR `LogView` (`ansi-log`, zero external crates), allowing zeropane to deliver rich developer previews while keeping its dependency footprint virtually unchanged and preserving zero idle redraws.

## What Changes

- Enable `rune-kit-core` features `"mermaid"` and `"ansi-log"` in `Cargo.toml` (adding only the pinned workspace-internal `rune-mermaid` crate; zero new third-party crates).
- **Mermaid diagrams (embedded & standalone)**:
  - Render ` ```mermaid ` fenced code blocks inside Markdown Quick Look previews as native Rune vector diagrams automatically (falling back to code blocks on unsupported or invalid syntax).
  - Route standalone `.mmd` and `.mermaid` UTF-8 files (case-insensitive, under the 256 KiB cap) to a rendered Mermaid diagram view by default, with a compact header toggle (`Source` / `Rendered`) to inspect raw source (with `Wrap` support in `Source` mode) and graceful fallback to source + notice when diagram syntax is unsupported or invalid.
- **Rich Diff / Patch viewer (`.diff`, `.patch`)**:
  - Parse valid unified diff/patch files (case-insensitive, under the 256 KiB cap) off the UI thread via `rune_kit_core::diff::parse` and render them in a virtualized `DiffView` supporting word-level diffs, file headers, hunk separators, and syntax coloring.
  - Display diff summary stats in the Quick Look subtitle (file count and `+added / -removed` lines), provide a compact header toggle (`Split` / `Unified`) to switch diff layout modes, and sync the existing `Wrap` (`⌥Z`) toggle with `DiffState::set_wrap`.
  - Fall back to syntax-highlighted source preview if a `.diff` / `.patch` file parses to zero diff files (e.g., empty or non-diff text), or to binary metadata on non-UTF-8 content.
- **ANSI-colored log viewer (`.ansi`, `.ans`, and ANSI-escaped UTF-8 logs)**:
  - Route `.ansi` / `.ans` files and plain-text / `.log` UTF-8 files containing ANSI CSI SGR escape sequences (`\x1b[`) (under the 256 KiB cap) to a virtualized `LogView` powered by `rune_kit_core::AnsiLog`, rendering 16/256/24-bit colors and text attributes cleanly while stripping escape codes on copy and honoring the existing `Wrap` (`⌥Z`) toggle.
  - Leave ordinary plain-text `.log` files without ANSI escapes on the existing lightweight plain-text preview path.
- Release `DiffState`, `AnsiLog`, and Mermaid preview payloads immediately on close or target switch to preserve minimal memory footprint and zero idle redraws.
- Add deterministic headless scenes (`preview-mermaid`, `preview-diff`, `preview-ansi-log`) verified via Rune `--tree` and `--snap`.

## Capabilities

### New Capabilities
<!-- None; this extends the existing Quick Look preview capability. -->

### Modified Capabilities
- `quick-look-preview`: Add native Mermaid diagram rendering (embedded in Markdown and standalone `.mmd`/`.mermaid`), rich virtualized Diff/Patch preview with Unified/Split mode toggle, and ANSI-colored log preview; update header controls, Wrap toggle visibility, subtitle formatting, and memory release requirements accordingly.

## Impact

- **Dependencies**: Enable `mermaid` and `ansi-log` features on existing `rune-kit-core` dependency in `Cargo.toml` (adds only workspace-internal `rune-mermaid`; zero new external crates; `#![forbid(unsafe_code)]` preserved).
- **Code**: `Cargo.toml`, `src/preview.rs`, `src/app.rs`, `src/ui.rs`, `src/main.rs`.
- **Performance & Memory**: All three new previews enforce the existing 256 KiB read cap, parse off the UI thread, virtualize long diffs/logs, clear retained `DiffState`/`AnsiLog` buffers on close/switch, and produce zero idle redraws when settled.
