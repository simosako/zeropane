# Proposal

## Why

With core dual-pane browsing, Quick Look preview, file operations, type-ahead selection, refresh/path jump, inline rename, and native macOS branding complete, zeropane is ready for public open-source release. To publish cleanly on GitHub and ship frictionless macOS binaries, the repository needs dual OSS license files (`MIT OR Apache-2.0`), complete `Cargo.toml` package metadata, a public-facing `README.md` with screenshots and keyboard shortcuts, a reproducible `.app` + Universal `.dmg` packaging script, and GitHub Actions workflows for continuous verification and tag-triggered releases.

## What Changes

- **Dual OSS licensing (`MIT OR Apache-2.0`) & Cargo metadata**:
  - Add `LICENSE-MIT` (copyright `Akira Shimosako`) and `LICENSE-APACHE` (Apache License 2.0) at the repository root.
  - Update `Cargo.toml` with `license = "MIT OR Apache-2.0"`, `authors`, `repository`, `homepage`, `readme`, `keywords`, and `categories`.
  - Add `/dist/` to `.gitignore` so local packaging outputs stay untracked.
- **Public-facing `README.md` & deterministic screenshots**:
  - Generate crisp, deterministic screenshots of the running app (`assets/screenshot-main.png` and `assets/screenshot-preview.png`) via Rune's headless `--scene` snapshots.
  - Author a concise, contributor-friendly English `README.md` covering project goals, screenshots, complete keyboard shortcut reference, `.dmg` installation (including unsigned-app Gatekeeper note), building from source, local `.dmg` packaging, and dual-licensing terms.
- **Reproducible macOS `.app` bundle & Universal `.dmg` packaging (`scripts/package-macos.sh`)**:
  - Build and package `zeropane.app` (`Contents/MacOS/zeropane`, `Contents/Resources/AppIcon.icns`, `Contents/Info.plist` with version injected from `Cargo.toml`, and ad-hoc `codesign`) into a compressed `.dmg` with an `/Applications` drag-to-install symlink and `.sha256` checksum.
  - Support `--arch universal` (default: builds `aarch64-apple-darwin` and `x86_64-apple-darwin`, combining via `lipo`) as well as `--arch arm64` and `--arch x86_64` so single-architecture builds remain a one-flag fallback if Universal binary size or cross-target builds ever become undesirable.
- **GitHub Actions CI & tag-triggered Release workflows**:
  - `.github/workflows/ci.yml`: runs `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test` on macOS (`macos-15`) for pushes to `main` and pull requests.
  - `.github/workflows/release.yml`: triggers on `v*` tags (and manual `workflow_dispatch`), verifies tag-to-`Cargo.toml` version consistency, runs tests, builds the Universal macOS `.dmg` + `.sha256` via `scripts/package-macos.sh --arch universal`, verifies the Universal Mach-O slices with `lipo -info`, and publishes the assets to GitHub Releases.

## Capabilities

### New Capabilities
- `oss-distribution`: Open-source licensing, public repository documentation, reproducible macOS `.app`/`.dmg` packaging (Universal default with single-arch option), and automated GitHub Actions CI and tag-triggered release publishing.

### Modified Capabilities
- *(None — existing application behavior specs remain unchanged.)*

## Impact

- **Dependencies**: None (uses Rust/Cargo, macOS built-in `lipo`, `codesign`, `hdiutil`, `shasum`, and standard GitHub Actions).
- **Repository files**:
  - `LICENSE-MIT`, `LICENSE-APACHE`
  - `README.md`
  - `assets/screenshot-main.png`, `assets/screenshot-preview.png`
  - `Cargo.toml`, `.gitignore`
  - `scripts/package-macos.sh`
  - `.github/workflows/ci.yml`, `.github/workflows/release.yml`
