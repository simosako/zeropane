# Proposal

## Why

Before packaging zeropane as an open-source macOS application (Change 8), the app needs a recognizable native macOS identity: a crisp custom application icon for the Dock, App Switcher, and `.app` bundle, plus a native macOS About panel that surfaces the crate version from `Cargo.toml` (`CARGO_PKG_VERSION`) without duplicating standard menu bar items. Adding runtime branding and reproducible icon assets now establishes a single source of truth for both `cargo run` development sessions and future `.app`/`.dmg` releases while keeping binary overhead minimal and idle CPU usage at zero.

## What Changes

- **Custom macOS application icon assets**:
  - Add a deterministic icon generation script (`scripts/generate-icon.py`) and generated assets:
    - `assets/AppIcon.png`: crisp macOS-style squircle dark dual-pane icon (1024×1024 master PNG for `.icns` generation, plus a compact 256×256 `assets/AppIcon-runtime.png` or compact PNG embedded at compile time via `include_bytes!` so runtime memory and binary size stay tiny).
    - `assets/AppIcon.icns`: multi-resolution macOS icon bundle built via Apple's native `sips` + `iconutil` so Change 8's `.app` bundle packaging can copy it directly into `Contents/Resources/AppIcon.icns`.
  - Call `rune::set_app_icon(...)` during startup so the custom icon appears in the macOS Dock and `⌘Tab` App Switcher even when launched directly via `cargo run` outside a `.app` bundle.
- **Native macOS About panel with version metadata**:
  - Add a dedicated `src/branding.rs` module exposing `APP_NAME` (`CARGO_PKG_NAME`), `APP_VERSION` (`CARGO_PKG_VERSION`), copyright, credits (including `MIT OR Apache-2.0` license summary), embedded icon bytes, and pure builders (`about_panel()`, `install_app_icon()`).
  - Register `MenuItem::about("About zeropane", ...)` alongside `.standard_menus()` in `src/main.rs` so Rune cleanly replaces AppKit's default About item (with no duplicate About or Quit items) and displays AppKit's standard About panel populated with `zeropane`, `Version <CARGO_PKG_VERSION>`, copyright, credits, and the custom app icon.

## Capabilities

### New Capabilities
- *(None — extends existing `dual-pane-workspace` capability.)*

### Modified Capabilities
- `dual-pane-workspace`: Add native macOS application branding requirements covering the custom runtime/bundle application icon and the native macOS About panel displaying the Cargo package version and metadata without duplicating standard app menu items.

## Impact

- **Dependencies**: None (uses Rune's built-in `rune::set_app_icon`, `rune::MenuItem::about`, and `rune::AboutPanel`; asset generation uses macOS built-in `sips`, `iconutil`, and standard `python3`).
- **Assets & scripts**:
  - `scripts/generate-icon.py`: reproducible, dependency-free (stdlib-only Python PNG generator + `sips` / `iconutil`) script producing crisp macOS squircle dual-pane icon assets.
  - `assets/AppIcon.png`: 1024×1024 master icon PNG (also reusable for README/docs in Change 8).
  - `assets/AppIcon-256.png`: compact 256×256 PNG (~10–25 KB) embedded into the binary via `include_bytes!` for `rune::set_app_icon` and `AboutPanel::icon`.
  - `assets/AppIcon.icns`: multi-size macOS iconset bundle for `.app` packaging in Change 8.
- **Source modules**:
  - `src/branding.rs`: application metadata constants (`CARGO_PKG_NAME`, `CARGO_PKG_VERSION`), embedded icon bytes, `about_panel()`, `install_app_icon()`, and unit tests validating PNG/icon decoding and About panel construction.
  - `src/main.rs`: register `mod branding`, invoke `branding::install_app_icon()` at startup, and wire `.menu_item(MenuItem::about("About zeropane", ...))` alongside `.standard_menus()`.
