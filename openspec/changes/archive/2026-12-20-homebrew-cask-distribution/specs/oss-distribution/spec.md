# Spec Delta

## ADDED Requirements

### Requirement: Homebrew custom tap Cask distribution
The project SHALL distribute zeropane through a dedicated public Homebrew custom tap (`simosako/homebrew-tap`) providing `Casks/zeropane.rb` backed by the official GitHub Releases Universal macOS `.dmg` and its SHA-256 checksum, and SHALL provide a deterministic local/CI script to render the Cask definition for any release version and checksum.

#### Scenario: User installs zeropane via Homebrew custom tap without manual quarantine removal
- **WHEN** a macOS user runs `brew install --cask simosako/tap/zeropane`
- **THEN** Homebrew downloads the Universal `.dmg` from GitHub Releases, verifies its SHA-256 checksum, installs `zeropane.app` into the user's Applications directory, and removes `com.apple.quarantine` from the installed `zeropane.app` during post-install so zeropane launches without requiring a manual `xattr` command

#### Scenario: User uninstalls and zaps zeropane via Homebrew
- **WHEN** a user runs `brew uninstall --cask --zap zeropane`
- **THEN** Homebrew removes `zeropane.app` and cleans up zeropane's persisted application state directory (`~/Library/Application Support/zeropane`)

#### Scenario: Cask rendering script produces a reproducible Cask file
- **WHEN** `scripts/render-homebrew-cask.sh --version <version> --sha256 <sha256>` is executed
- **THEN** it validates the version and 64-character hexadecimal SHA-256 input and outputs a valid `Casks/zeropane.rb` referencing `https://github.com/simosako/zeropane/releases/download/v<version>/zeropane-<version>-macos-universal.dmg`, declaring `depends_on macos: :ventura`, installing `zeropane.app`, clearing `com.apple.quarantine` in `postflight_steps`, and declaring `zap` for `~/Library/Application Support/zeropane`

## MODIFIED Requirements

### Requirement: Public OSS README documentation
The repository SHALL provide an English `README.md` at the repository root documenting zeropane's macOS dual-pane features, visual screenshots, keyboard shortcuts, installation steps (both Homebrew custom tap and manual `.dmg` download), source build instructions, and license terms.

#### Scenario: Contributors and users find installation and shortcuts in README
- **WHEN** a visitor opens the repository's `README.md` on GitHub
- **THEN** the document displays up-to-date screenshots of zeropane, a complete keyboard shortcut reference matching implemented bindings, Homebrew custom tap installation and upgrade instructions (`brew install --cask simosako/tap/zeropane` and `brew upgrade --cask zeropane`) with a transparent note explaining that the Cask clears `com.apple.quarantine` for the ad-hoc signed build, fallback manual `.dmg` installation instructions (including Gatekeeper guidance), local build/packaging commands, and `MIT OR Apache-2.0` licensing terms

### Requirement: Automated GitHub Actions CI and tag-triggered releases
The repository SHALL include GitHub Actions workflows that verify formatting, linting, and tests on macOS for pushes and pull requests, automatically build and publish a Universal macOS `.dmg` release when a `v*` tag is pushed, and automatically update `Casks/zeropane.rb` in `simosako/homebrew-tap` after the release is published.

#### Scenario: CI workflow checks code quality on main and pull requests
- **WHEN** commits are pushed to `main` or a pull request is opened or updated
- **THEN** the macOS CI workflow runs `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test`

#### Scenario: Pushing a version tag builds and publishes a macOS DMG release
- **WHEN** a Git tag matching `v*` (such as `v0.1.0`) is pushed to GitHub
- **THEN** the release workflow verifies that the tag matches `Cargo.toml`'s version, runs tests, builds the Universal `.dmg` and `.sha256` via `scripts/package-macos.sh --arch universal`, confirms both `arm64` and `x86_64` slices via `lipo -info`, attaches the artifacts to a GitHub Release, and exposes the release version and SHA-256 checksum to downstream release jobs

#### Scenario: Tag release automatically updates the Homebrew custom tap
- **WHEN** the `package` job succeeds on a `v*` tag push and `HOMEBREW_TAP_TOKEN` is configured
- **THEN** the follow-up `update-homebrew-tap` job renders `Casks/zeropane.rb` with the new version and Universal `.dmg` SHA-256 checksum and commits and pushes the update to `simosako/homebrew-tap` without affecting the already-published GitHub Release if the tap update fails

#### Scenario: Manual workflow_dispatch dry runs do not modify the Homebrew tap
- **WHEN** the release workflow is triggered manually via `workflow_dispatch`
- **THEN** the workflow builds and uploads dry-run workflow artifacts only and skips both GitHub Release publication and Homebrew tap updates
