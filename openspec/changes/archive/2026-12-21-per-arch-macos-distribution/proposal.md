# Proposal

## Why

zeropane currently builds and publishes a single macOS Universal (`arm64` + `x86_64`) `.dmg` on tag releases, which originally simplified manual downloads during early development. Now that Homebrew (`brew install --cask simosako/tap/zeropane`) is the recommended installation method, shipping a Universal binary doubles both download size and installed app bundle size without benefiting Homebrew users. Switching to separate Apple Silicon (`arm64`) and Intel (`x86_64`) `.dmg` artifacts while using Homebrew Cask's built-in `arch` selection cuts download and on-disk binary size roughly in half while keeping the exact same `brew install` and `brew upgrade` commands for every Mac.

## What Changes

- **BREAKING**: Replace the tag-triggered Universal `.dmg` release asset (`zeropane-<version>-macos-universal.dmg`) on GitHub Releases with two architecture-specific `.dmg` artifacts and matching `.sha256` checksums: `zeropane-<version>-macos-arm64.dmg` (Apple Silicon) and `zeropane-<version>-macos-x86_64.dmg` (Intel).
- Update `.github/workflows/release.yml` to build, verify (`lipo -info` and `shasum -a 256 -c`), and publish both `arm64` and `x86_64` `.dmg` packages on `v*` tag pushes, passing both `sha256_arm64` and `sha256_x86_64` outputs to the `update-homebrew-tap` job.
- **BREAKING**: Update `scripts/render-homebrew-cask.sh` to take `--sha256-arm64` and `--sha256-x86_64` instead of `--sha256`, and render `Casks/zeropane.rb` with Homebrew Cask's `arch arm: "arm64", intel: "x86_64"`, per-architecture `sha256`, and `zeropane-#{version}-macos-#{arch}.dmg` URL.
- Update `README.md` manual `.dmg` download instructions to list the Apple Silicon (`arm64`) and Intel (`x86_64`) downloads while keeping Homebrew install/upgrade commands unchanged.
- Keep `scripts/package-macos.sh` supporting `--arch arm64`, `--arch x86_64`, and `--arch universal` for local packaging flexibility.

## Capabilities

### New Capabilities

<!-- None -->

### Modified Capabilities

- `oss-distribution`: Transition automated tag releases, Homebrew Cask rendering/distribution, and README manual download guidance from a single Universal `.dmg` to separate `arm64` and `x86_64` `.dmg` artifacts with automatic Homebrew Cask architecture selection.

## Impact

- Affected files: `.github/workflows/release.yml`, `scripts/render-homebrew-cask.sh`, `README.md` (and `scripts/package-macos.sh` only if minor cleanup is needed).
- Downstream tap: `simosako/homebrew-tap` (`Casks/zeropane.rb`) will switch to architecture-specific URLs and checksums on the next `v*` tag release. Existing Homebrew users upgrade transparently via `brew upgrade --cask zeropane` because the Cask token and installed app name remain unchanged.
- Direct links to `zeropane-<version>-macos-universal.dmg` will no longer exist for new releases; manual download users select either the `arm64` or `x86_64` `.dmg`.
- No changes to Rust source code, application runtime behavior, or `Cargo.toml` dependencies.
