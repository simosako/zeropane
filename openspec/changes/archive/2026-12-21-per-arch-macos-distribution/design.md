# Design

## Context

See `proposal.md` for motivation and scope.

Currently, `scripts/package-macos.sh` already supports `--arch universal`, `--arch arm64`, and `--arch x86_64`, outputting `dist/zeropane-<version>-macos-<arch>.dmg` and `dist/zeropane-<version>-macos-<arch>.dmg.sha256` (while staging the app bundle at `dist/zeropane.app`). `.github/workflows/release.yml` runs on a single `macos-15` runner with both `aarch64-apple-darwin` and `x86_64-apple-darwin` Rust targets installed, currently invoking `--arch universal` and exporting one `sha256` output to the downstream `update-homebrew-tap` job. `scripts/render-homebrew-cask.sh` renders `Casks/zeropane.rb` with a single `sha256` and a fixed `-macos-universal.dmg` URL.

## Goals / Non-Goals

**Goals:**
- Produce verified single-architecture `arm64` and `x86_64` `.dmg` packages (and `.sha256` files) on `v*` tag releases without adding extra CI runner complexity.
- Keep the Homebrew user experience identical across Apple Silicon and Intel Macs (`brew install --cask simosako/tap/zeropane` and `brew upgrade --cask zeropane`), with Homebrew automatically resolving the matching architecture `.dmg` and checksum.
- Keep `scripts/package-macos.sh` backward-compatible for local `arm64`, `x86_64`, and `universal` builds.

**Non-Goals:**
- Publishing a third Universal `.dmg` alongside the per-architecture `.dmg` files on GitHub Releases.
- Introducing Apple Developer signing/notarization, Sparkle auto-updates, or Rust binary size changes in `Cargo.toml`.
- Retroactively modifying already-published historical GitHub Releases.

## Decisions

### 1. Publish only `arm64` and `x86_64` DMGs on GitHub Releases
- **Choice**: Publish `zeropane-<version>-macos-arm64.dmg` (+ `.sha256`) and `zeropane-<version>-macos-x86_64.dmg` (+ `.sha256`) on tag releases; drop `zeropane-<version>-macos-universal.dmg` from release assets.
- **Rationale**: Homebrew is the primary recommended channel and selects the correct architecture automatically. Dropping the Universal `.dmg` keeps GitHub Releases concise (4 files instead of 6) and ensures manual downloaders also benefit from the ~50% smaller download and app footprint. `scripts/package-macos.sh --arch universal` remains available for local use if needed.
- **Alternative considered**: Publishing `universal` in addition to `arm64` and `x86_64`. Rejected as unnecessary asset duplication given Homebrew-first distribution.

### 2. Use Homebrew Cask `arch` and keyed `sha256` stanzas
- **Choice**: Render `Casks/zeropane.rb` using Homebrew Cask DSL's built-in `arch` and per-architecture `sha256` stanzas:
  ```ruby
  cask "zeropane" do
    arch arm: "arm64", intel: "x86_64"

    version "<version>"
    sha256 arm:   "<sha256-arm64>",
           intel: "<sha256-x86_64>"

    url "https://github.com/simosako/zeropane/releases/download/v#{version}/zeropane-#{version}-macos-#{arch}.dmg"
    ...
  ```
- **Rationale**: Idiomatic Homebrew Cask DSL supported natively across modern Homebrew versions (including Homebrew 7+). Avoids duplicating `url` blocks and maps directly to the existing `zeropane-<version>-macos-<arch>.dmg` naming convention produced by `scripts/package-macos.sh`.
- **Alternative considered**: Separate `on_arm` / `on_intel` blocks with duplicated `url` and `sha256`. Rejected as more verbose with no functional advantage.

### 3. Build both architectures sequentially in the single `macos-15` `package` job
- **Choice**: In `.github/workflows/release.yml`, run `./scripts/package-macos.sh --arch arm64` followed by `./scripts/package-macos.sh --arch x86_64` within the existing `macos-15` `package` job, verifying `lipo -info dist/zeropane.app/Contents/MacOS/zeropane` immediately after each packaging run (before the second run overwrites `dist/zeropane.app`) and asserting that the reported architecture matches the requested slice (`arm64` / `x86_64` non-fat binary).
- **Rationale**: Both `aarch64-apple-darwin` and `x86_64-apple-darwin` targets are already compiled on the same `macos-15` runner today. Keeping them in one job reuses a single checkout, Rust toolchain setup, and `Swatinem/rust-cache` restoration, avoids inter-job artifact staging/merging, and exports `version`, `sha256_arm64`, and `sha256_x86_64` directly from `package` to `update-homebrew-tap`.
- **Alternative considered**: A 2-job GitHub Actions matrix (`arm64`, `x86_64`) plus a fan-in publish job. Rejected as over-engineered for a fast Rust build that already cross-compiles both targets on one runner.

### 4. Align `workflow_dispatch` dry-run defaults with tag releases
- **Choice**: Update the `workflow_dispatch` `arch` choice input to default to `all` (building both `arm64` and `x86_64`, matching tag releases), while retaining `arm64`, `x86_64`, and `universal` options for targeted dry runs.
- **Rationale**: Ensures manual dry-run tests exercise the exact same dual-DMG build path used by real tag releases by default.

### 5. Explicit per-architecture CLI flags in `scripts/render-homebrew-cask.sh`
- **Choice**: Replace `--sha256` with required `--sha256-arm64` and `--sha256-x86_64` flags. Validate both inputs independently as 64-character hexadecimal strings (lowercased) and keep atomic writes via temporary file + `mv`.
- **Rationale**: Eliminates any ambiguity about which checksum belongs to which architecture and fails fast in CI if either checksum is missing or malformed.

## Risks / Trade-offs

- **[Risk] Existing scripts or bookmarks linking directly to `zeropane-<version>-macos-universal.dmg` break on new releases** → Mitigation: Historical releases retain their existing Universal `.dmg` assets unchanged; `README.md` clearly documents the new Apple Silicon (`arm64`) and Intel (`x86_64`) filenames, and Homebrew users are unaffected.
- **[Risk] Sequential `package-macos.sh` runs overwrite `dist/zeropane.app`** → Mitigation: Each run writes a distinct `dist/zeropane-<version>-macos-<arch>.dmg` and `.sha256` file, and `lipo -info` verification runs immediately after each `package-macos.sh` invocation before the next architecture overwrites `dist/zeropane.app`.
- **[Risk] Cask syntax regression in `simosako/homebrew-tap` goes unnoticed until tag release** → Mitigation: Validate rendered Cask output locally with Ruby syntax checking (`ruby -c`) and verify `scripts/render-homebrew-cask.sh` error handling during implementation before cutting a release.

## Migration Plan

1. Merge the updated workflow, Cask renderer, and documentation into `main`.
2. On the next `v*` tag push, GitHub Actions publishes the `arm64` and `x86_64` `.dmg` assets and automatically commits the updated `Casks/zeropane.rb` to `simosako/homebrew-tap`.
3. Existing Homebrew users run `brew upgrade --cask zeropane` as usual; Homebrew replaces the previously installed Universal `zeropane.app` with the native single-architecture build cleanly.
4. Rollback (if needed): Revert the commit in `zeropane` (and `Casks/zeropane.rb` in `simosako/homebrew-tap`), or run `package-macos.sh --arch universal` to restore a Universal build.
