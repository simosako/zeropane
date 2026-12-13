# Design

## Context

zeropane already builds cleanly on macOS with Rust 2024, `#![forbid(unsafe_code)]`, `assets/AppIcon.icns`, and `Cargo.toml` version `0.1.0`. The repository currently has no license files, no `README.md`, no `.app`/`.dmg` packaging script, and no `.github/workflows/` CI/CD automation.

See `proposal.md` for motivation and `specs/oss-distribution/spec.md` for requirements.

## Goals / Non-Goals

**Goals:**
- Complete OSS publication readiness with standard Rust dual licensing (`MIT OR Apache-2.0`), accurate `Cargo.toml` metadata, and a clean English `README.md` illustrated by deterministic headless Rune screenshots.
- Ship a self-contained, zero-third-party-tool macOS packaging script (`scripts/package-macos.sh`) using only Apple's built-in `lipo`, `codesign`, `plutil`, `hdiutil`, and `shasum`.
- Default tag-triggered GitHub Releases to a Universal macOS `.dmg` (`arm64` + `x86_64`), while keeping `--arch arm64` a single-flag option in both the packaging script and workflow should Universal binary size or cross-compilation maintenance ever prompt switching to Apple Silicon-only.
- Run macOS CI (`cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`) automatically on pushes to `main` and pull requests.

**Non-Goals:**
- Apple Developer ID notarization / stapling — omitted until an Apple Developer signing certificate is configured (documented transparently in `README.md` with the Gatekeeper `xattr` command for ad-hoc signed builds).
- Homebrew Cask tap or `crates.io` publication — can follow after the first tagged GitHub Release.
- Windows or Linux CI matrices — zeropane is strictly macOS-only.

## Decisions

### 1. Packaging Script Design (`scripts/package-macos.sh`)
- **Choice**: Implement a strict POSIX/Bash (`set -euo pipefail`) script supporting:
  - `--arch universal|arm64|x86_64` (default: `universal`)
  - `--out-dir <dir>` (default: `dist`)
  - `--version <semver>` (default: parsed directly from `Cargo.toml` `[package] version`)
  - `--skip-dmg` (optional, useful when only inspecting `.app`)
  - `--binary <path>` (optional pre-built binary override for fast local bundle verification)
- **Universal build flow (`--arch universal`)**:
  1. Ensure `aarch64-apple-darwin` and `x86_64-apple-darwin` targets are available (clear actionable error message if a local machine lacks one).
  2. Build both targets with `cargo build --release --locked --target <triple>`.
  3. Combine binaries via `lipo -create -output <app>/Contents/MacOS/zeropane <arm64_bin> <x86_64_bin>`.
  4. Verify slices via `lipo -info`.
- **Bundle & DMG assembly**:
  - Write `Contents/Info.plist` with `CFBundleIdentifier = dev.zeropane.app`, `CFBundleIconFile = AppIcon`, `CFBundleShortVersionString = <version>`, `CFBundleVersion = <version>`, `LSMinimumSystemVersion = 13.0`, `NSHighResolutionCapable = true`, `NSHumanReadableCopyright = © 2026 Akira Shimosako`, and `LSApplicationCategoryType = public.app-category.utilities`, validating syntax with `plutil -lint`.
  - Copy `assets/AppIcon.icns` into `Contents/Resources/AppIcon.icns`.
  - Run `codesign --force --deep --sign - <app>` so Apple Silicon macOS accepts the bundle cleanly.
  - Stage `<app>` and `ln -s /Applications <staging>/Applications` inside a temp directory, then run `hdiutil create -volname "zeropane" -srcfolder <staging> -ov -format UDZO <dmg>`.
  - Generate `<dmg>.sha256` with `shasum -a 256` (basename-only format for clean `shasum -a 256 -c` verification).
- **Rationale**: Zero external tools (no `create-dmg` / Homebrew dependency in CI), deterministic output, and clean switching between `universal` and `arm64`.

### 2. GitHub Actions Workflows (`.github/workflows/ci.yml` & `release.yml`)
- **Choice**:
  - `ci.yml`: Runs on `macos-15` for `push` to `main` and `pull_request`, using `dtolnay/rust-toolchain@stable` (`components: rustfmt, clippy`) and `Swatinem/rust-cache@v2` for fast cached builds. Executes `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test --locked`.
  - `release.yml`: Triggers on `push` tags matching `v*` and manual `workflow_dispatch` (with optional `arch` input defaulting to `universal`). Runs on `macos-15` with `targets: aarch64-apple-darwin,x86_64-apple-darwin`:
    1. On tag pushes, verifies `${GITHUB_REF_NAME#v}` equals `Cargo.toml`'s `[package] version` to prevent mismatched release tags.
    2. Runs `cargo fmt --check` and `cargo test --locked`.
    3. Runs `./scripts/package-macos.sh --arch "${ARCH}"` and prints binary slice info (`lipo -info`) and `.dmg` size (`ls -lh`).
    4. On tag pushes, uploads `dist/*.dmg` and `dist/*.dmg.sha256` via `softprops/action-gh-release@v2` with `generate_release_notes: true`. On `workflow_dispatch`, uploads them as workflow artifacts so builds can be dry-run tested without cutting a public release!
- **Rationale**: `workflow_dispatch` dry-run support lets the maintainer test Universal builds and inspect `.dmg` size/build time on GitHub Actions before tagging `v0.1.0`.

### 3. Deterministic Screenshots & Public `README.md`
- **Choice**: Generate `assets/screenshot-main.png` (`--scene default`) and `assets/screenshot-preview.png` (`--scene preview-code`) using Rune's headless `--snap` renderer so `README.md` displays real, up-to-date, personal-data-free visuals of zeropane rather than stale mockups.
- **Rationale**: Keeps OSS hygiene spotless (no personal file listings) while showcasing both the dual-pane workspace and Quick Look code preview accurately.

## Risks / Trade-offs

- **[Cross-compiling `x86_64-apple-darwin` on `macos-15` Apple Silicon runner]** → All current dependencies (`rune`, `wgpu`/Metal, `objc2`, `trash`, `icu_provider`) compile natively against the macOS universal SDK; if any dependency ever fails on `x86_64-apple-darwin` or makes the Universal `.dmg` disproportionately large, `scripts/package-macos.sh --arch arm64` and the `workflow_dispatch` input make switching to Apple Silicon-only trivial.
- **[Local verification without `x86_64-apple-darwin` target installed]** → Local verification will run `./scripts/package-macos.sh --arch arm64` end-to-end (validating `.app`, `plutil -lint`, `codesign --verify`, `hdiutil`, `.dmg` mount check, and `.sha256`), and check shell syntax (`bash -n`) + YAML syntax (`python3` / `ruby -ryaml`) for both workflows.
- **[Unsigned `.dmg` Gatekeeper prompt on macOS]** → Ad-hoc signing satisfies Apple Silicon Mach-O execution rules while `README.md` explicitly documents the one-line `xattr -dr com.apple.quarantine /Applications/zeropane.app` workaround until Developer ID notarization is added.
