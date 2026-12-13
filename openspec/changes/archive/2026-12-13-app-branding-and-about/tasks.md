# Tasks

## 1. Reproducible macOS Application Icon Assets

- [x] 1.1 Create `scripts/generate-icon.py` (stdlib-only Python + macOS `sips`/`iconutil`) and generate `assets/AppIcon.png` (1024×1024 master), `assets/AppIcon-256.png` (compact embedded runtime PNG), and `assets/AppIcon.icns` (multi-resolution macOS icon bundle); verify via `python3 scripts/generate-icon.py`, `file assets/AppIcon.*`, and visual inspection of `assets/AppIcon.png` and `assets/AppIcon-256.png`.

## 2. Branding Module and Native About Panel Wiring

- [x] 2.1 Add `src/branding.rs` with `APP_NAME` (`CARGO_PKG_NAME`), `APP_VERSION` (`CARGO_PKG_VERSION`), `APP_COPYRIGHT`, `APP_CREDITS`, embedded `APP_ICON_PNG` (`include_bytes!("../assets/AppIcon-256.png")`), `about_panel()`, `install_app_icon()`, and `show_about_panel()`, plus unit tests verifying PNG integrity, size budget, `CARGO_PKG_VERSION` binding, and `rune::set_app_icon` decoding; wire `mod branding`, `branding::install_app_icon()`, and `.menu_item(MenuItem::about("About zeropane", ...))` alongside `.standard_menus()` in `src/main.rs`; verify with `cargo test branding::`.

## 3. End-to-End Verification

- [x] 3.1 Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `rune check`, headless Rune verification (`--scene default` confirming `at-rest frames 0`), and `codegraph sync`.
