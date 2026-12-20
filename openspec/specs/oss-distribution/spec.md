# oss-distribution Specification

## Purpose

Defines open-source licensing, public repository documentation, reproducible macOS `.app` and `.dmg` packaging, and automated GitHub Actions CI and tag-triggered release publishing for zeropane.

## Requirements

### Requirement: Dual open-source licensing and Cargo package metadata
The repository SHALL be dual-licensed under `MIT OR Apache-2.0` with complete license texts at the repository root and matching package metadata in `Cargo.toml`.

#### Scenario: License files and Cargo manifest agree
- **WHEN** a user or tool inspects the repository root and `Cargo.toml`
- **THEN** both `LICENSE-MIT` (naming `Akira Shimosako`) and `LICENSE-APACHE` are present, and `Cargo.toml` declares `license = "MIT OR Apache-2.0"` along with author, repository, homepage, readme, keywords, and categories metadata

### Requirement: Public OSS README documentation
The repository SHALL provide an English `README.md` at the repository root documenting zeropane's macOS dual-pane features, visual screenshots, keyboard shortcuts, installation steps (both Homebrew custom tap and architecture-specific manual `.dmg` downloads), source build instructions, and license terms.

#### Scenario: Contributors and users find installation and shortcuts in README
- **WHEN** a visitor opens the repository's `README.md` on GitHub
- **THEN** the document displays up-to-date screenshots of zeropane, a complete keyboard shortcut reference matching implemented bindings, Homebrew custom tap installation and upgrade instructions (`brew install --cask simosako/tap/zeropane` and `brew upgrade --cask zeropane`) with a transparent note explaining that the Cask clears `com.apple.quarantine` for the ad-hoc signed build, fallback manual `.dmg` installation instructions identifying the Apple Silicon (`arm64`) and Intel (`x86_64`) downloads (including Gatekeeper guidance), local build/packaging commands, and `MIT OR Apache-2.0` licensing terms

### Requirement: Reproducible macOS app bundle and DMG packaging
The repository SHALL provide a macOS packaging script that assembles a valid `zeropane.app` bundle (binary, `AppIcon.icns`, versioned `Info.plist`, and ad-hoc code signature) and packages it into a compressed `.dmg` with an `/Applications` link and SHA-256 checksum, supporting Universal (`arm64` + `x86_64`) builds as well as single-architecture builds.

#### Scenario: Packaging script creates a valid macOS app bundle and DMG
- **WHEN** `scripts/package-macos.sh` runs on macOS
- **THEN** it produces `zeropane.app` containing `Contents/MacOS/zeropane`, `Contents/Resources/AppIcon.icns`, a valid `Contents/Info.plist` whose `CFBundleShortVersionString` and `CFBundleVersion` match `Cargo.toml`, an ad-hoc code signature, a compressed `.dmg` with an `/Applications` symlink, and a matching `.sha256` file

#### Scenario: Universal mode builds and merges arm64 and x86_64 binaries
- **WHEN** `scripts/package-macos.sh --arch universal` runs with both macOS Rust targets installed
- **THEN** it builds release binaries for `aarch64-apple-darwin` and `x86_64-apple-darwin`, combines them with `lipo` into a single Universal Mach-O binary inside `zeropane.app`, and outputs `zeropane-<version>-macos-universal.dmg`

#### Scenario: Single-architecture mode provides a clean fallback
- **WHEN** `scripts/package-macos.sh --arch arm64` (or `--arch x86_64`) runs
- **THEN** it builds and packages a single-architecture binary cleanly into `zeropane-<version>-macos-<arch>.dmg` without requiring the opposite Rust target

### Requirement: Automated GitHub Actions CI and tag-triggered releases
The repository SHALL include GitHub Actions workflows that verify formatting, linting, and tests on macOS for pushes and pull requests, automatically build and publish separate Apple Silicon (`arm64`) and Intel (`x86_64`) macOS `.dmg` releases when a `v*` tag is pushed, and automatically update `Casks/zeropane.rb` in `simosako/homebrew-tap` after the release is published.

#### Scenario: CI workflow checks code quality on main and pull requests
- **WHEN** commits are pushed to `main` or a pull request is opened or updated
- **THEN** the macOS CI workflow runs `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test`

#### Scenario: Pushing a version tag builds and publishes a macOS DMG release
- **WHEN** a Git tag matching `v*` (such as `v0.4.0`) is pushed to GitHub
- **THEN** the release workflow verifies that the tag matches `Cargo.toml`'s version, runs tests, builds both `zeropane-<version>-macos-arm64.dmg` and `zeropane-<version>-macos-x86_64.dmg` along with their `.sha256` checksum files via `scripts/package-macos.sh`, verifies each binary's Mach-O architecture via `lipo -info` and each checksum via `shasum -a 256 -c`, attaches all four artifacts to a GitHub Release without publishing a Universal `.dmg`, and exposes the release version plus both `arm64` and `x86_64` SHA-256 checksums to downstream release jobs

#### Scenario: Tag release automatically updates the Homebrew custom tap
- **WHEN** the `package` job succeeds on a `v*` tag push and `HOMEBREW_TAP_TOKEN` is configured
- **THEN** the follow-up `update-homebrew-tap` job renders `Casks/zeropane.rb` with the new version and both the `arm64` and `x86_64` `.dmg` SHA-256 checksums and commits and pushes the update to `simosako/homebrew-tap` without affecting the already-published GitHub Release if the tap update fails

#### Scenario: Manual workflow_dispatch dry runs do not modify the Homebrew tap
- **WHEN** the release workflow is triggered manually via `workflow_dispatch`
- **THEN** the workflow builds and uploads dry-run workflow artifacts only and skips both GitHub Release publication and Homebrew tap updates

### Requirement: Homebrew custom tap Cask distribution
The project SHALL distribute zeropane through a dedicated public Homebrew custom tap (`simosako/homebrew-tap`) providing `Casks/zeropane.rb` backed by the official GitHub Releases per-architecture macOS `.dmg` files (`arm64` and `x86_64`) and their SHA-256 checksums, and SHALL provide a deterministic local/CI script to render the Cask definition for any release version and checksum pair.

#### Scenario: User installs zeropane via Homebrew custom tap without manual quarantine removal
- **WHEN** a macOS user on either Apple Silicon or Intel runs `brew install --cask simosako/tap/zeropane`
- **THEN** Homebrew automatically selects the matching `arm64` or `x86_64` `.dmg` from GitHub Releases using the Cask's `arch` stanza, verifies the matching SHA-256 checksum, installs `zeropane.app` into the user's Applications directory, and removes `com.apple.quarantine` from the installed `zeropane.app` during post-install so zeropane launches without requiring a manual `xattr` command

#### Scenario: User uninstalls and zaps zeropane via Homebrew
- **WHEN** a user runs `brew uninstall --cask --zap zeropane`
- **THEN** Homebrew removes `zeropane.app` and cleans up zeropane's persisted application state directory (`~/Library/Application Support/zeropane`)

#### Scenario: Cask rendering script produces a reproducible Cask file
- **WHEN** `scripts/render-homebrew-cask.sh --version <version> --sha256-arm64 <sha256-arm64> --sha256-x86_64 <sha256-x86_64>` is executed
- **THEN** it validates the version and both 64-character hexadecimal SHA-256 inputs and outputs a valid `Casks/zeropane.rb` declaring `arch arm: "arm64", intel: "x86_64"`, per-architecture `sha256 arm: ..., intel: ...`, URL `https://github.com/simosako/zeropane/releases/download/v#{version}/zeropane-#{version}-macos-#{arch}.dmg`, `depends_on macos: :ventura`, `app "zeropane.app"`, quarantine removal in `postflight_steps`, and `zap` for `~/Library/Application Support/zeropane`
