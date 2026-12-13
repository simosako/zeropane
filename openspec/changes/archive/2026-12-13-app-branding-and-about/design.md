# Design

## Context

`src/main.rs` currently launches Rune with `.standard_menus()` and `rune::set_app_id("dev.zeropane.app")`, without a custom application icon or About panel override. Because development builds run via `cargo run` outside a `.app` bundle, macOS shows the generic executable icon in the Dock and an unpopulated default About panel. Rune natively provides `rune::set_app_icon`, `rune::MenuItem::about`, and `rune::AboutPanel` (backed by AppKit's `NSApplication::orderFrontStandardAboutPanelWithOptions:`).

See `proposal.md` for motivation and `specs/dual-pane-workspace/spec.md` for behavioral requirements.

## Goals / Non-Goals

**Goals:**
- Provide a crisp, distinctive, macOS-native squircle icon representing zeropane's dark dual-pane layout (`assets/AppIcon.png`, `assets/AppIcon-256.png`, `assets/AppIcon.icns`) reproducible from a dependency-free script (`scripts/generate-icon.py`).
- Keep binary size and memory footprint minimal by embedding a compact 256×256 PNG (~10–25 KB) via `include_bytes!` for runtime Dock/App Switcher and About panel icon display.
- Keep `Cargo.toml`'s `version` as the single source of truth via `env!("CARGO_PKG_VERSION")` inside `AboutPanel`.
- Replace AppKit's default About menu item cleanly via `MenuItem::about` alongside `.standard_menus()` with zero duplicate About or Quit items and zero idle redraws (`at-rest frames 0`).

**Non-Goals:**
- `.app` bundle creation, `Info.plist` generation, `.dmg` creation, or GitHub Actions CI — handled in Change 8 (`oss-release-and-ci`).
- Custom in-window About modal UI — AppKit's native standard About panel is lighter, matches macOS HIG, and adds zero Rune UI tree nodes.
- Adding external image-encoding or icon-generation crates to `Cargo.toml`.

## Decisions

### 1. Reproducible Dependency-Free Icon Pipeline (`scripts/generate-icon.py` + `sips` + `iconutil`)
- **Choice**: Author `scripts/generate-icon.py` using only Python 3's standard library (`math`, `struct`, `zlib`, `subprocess`, `tempfile`, `pathlib`) to render a high-precision, anti-aliased 1024×1024 macOS squircle icon with:
  - Standard macOS icon canvas proportions (~82% squircle body with subtle border highlight and soft drop shadow on a transparent canvas).
  - Deep slate-charcoal dark surface matching `src/theme.rs` (`#1A1D24` → `#242934` subtle vertical gradient) with two crisp symmetric side-by-side pane cards separated by a hairline divider.
  - Active left-pane accent highlight in zeropane's signature blue (`#2A7FFF`) with clean minimalist file-row bars so the dual-pane identity is immediately legible even at 16×16 / 32×32 Dock sizes.
  - Downsample to `assets/AppIcon-256.png` and build `assets/AppIcon.icns` (all standard 16–512 @1x/@2x iconset entries) using macOS built-in `sips` and `iconutil -c icns`.
- **Alternatives considered**:
  - *AI-generated raster image only*: hard to keep pixel-symmetric at small sizes, larger PNG footprint, and not reproducible from source in an OSS repository.
  - *Adding a Rust `image` / `icns` crate*: unnecessary compile-time and dependency bloat for static build-time assets.
- **Rationale**: Zero external dependencies, small binary footprint, razor-sharp symmetry at every Retina size, and 100% reproducible by any OSS contributor on macOS.

### 2. Dedicated `src/branding.rs` Module
- **Choice**: Centralize branding metadata and Rune integration in `src/branding.rs`:
  - `pub const APP_NAME: &str = env!("CARGO_PKG_NAME");`
  - `pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");`
  - `pub const APP_COPYRIGHT: &str = "© 2026 Akira Shimosako";`
  - `pub const APP_CREDITS: &str = "Lightweight native macOS dual-pane file manager.\nLicensed under MIT OR Apache-2.0.";`
  - `pub const APP_ICON_PNG: &[u8] = include_bytes!("../assets/AppIcon-256.png");`
  - `pub fn about_panel() -> AboutPanel`: constructs `AboutPanel::new().name(APP_NAME).version(APP_VERSION).build("").copyright(APP_COPYRIGHT).credits(APP_CREDITS).icon(APP_ICON_PNG)`.
    - Passing `.build("")` explicitly tells AppKit to omit `(CFBundleVersion)` so standalone `cargo run` launches render `"Version 0.1.0"` cleanly without empty or bogus build suffixes.
  - `pub fn install_app_icon() -> Result<(), String>`: delegates to `rune::set_app_icon(APP_ICON_PNG)`.
  - `pub fn show_about_panel()`: calls `about_panel().show()` and ignores errors cleanly without panicking (e.g., if ever invoked outside macOS main thread).
- **Rationale**: Keeps `src/main.rs` concise, enforces `#![forbid(unsafe_code)]`, and allows deterministic unit tests verifying PNG integrity, size budget, `CARGO_PKG_VERSION` binding, and `rune::set_app_icon` AppKit decoding.

### 3. Native Menu Wiring in `src/main.rs`
- **Choice**: Keep `.standard_menus()` and append `.menu_item(MenuItem::about("About zeropane", |_, _| branding::show_about_panel()))` on `App::new(spec)`, and call `let _ = branding::install_app_icon();` before `App::new(spec)` (after `rune::set_app_id("dev.zeropane.app")`).
- **Rationale**: Rune's `MenuItem::about` sets `replaces_about = true` (`ABOUT_REPLACEMENT` tag on macOS), replacing AppKit's default About menu item in-place without adding any duplicate About or Quit items.

## Risks / Trade-offs

- **[Icon legibility at small Dock/Finder sizes]** → Keep the dual-pane icon geometry bold and high-contrast with thick clean shapes (avoid hairline details under 24 px on the 1024 px canvas) and visually inspect `assets/AppIcon.png` and `assets/AppIcon-256.png` via `read_file` before finishing.
- **[Runtime binary size from embedded icon]** → Embedding `assets/AppIcon-256.png` instead of the 1024×1024 master keeps embedded bytes small (~10–25 KB) while remaining razor-sharp at 128 pt @2x Retina in both the macOS Dock and the standard About panel (64×64 pt).
- **[Headless / test safety]** → `rune::set_app_icon` explicitly no-ops in headless runs after validating image decoding, and `AboutPanel::show` is only invoked from the macOS menu callback, so headless snapshots and `at-rest frames 0` remain completely unaffected.
