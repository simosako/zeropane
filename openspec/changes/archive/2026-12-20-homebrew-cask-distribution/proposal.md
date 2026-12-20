# Proposal

## Why

Installing zeropane currently requires downloading a `.dmg` from GitHub Releases, dragging `zeropane.app` to `/Applications`, and manually running `xattr -dr com.apple.quarantine /Applications/zeropane.app` because the app is ad-hoc signed without paid Apple Developer Program notarization. Distributing zeropane through a dedicated Homebrew custom tap (`simosako/homebrew-tap`) with automated Cask updates on every GitHub Release eliminates manual quarantine commands on install and upgrade while keeping distribution zero-cost and native to macOS developer workflows.

## What Changes

- Publish a Homebrew Cask definition (`Casks/zeropane.rb`) in a dedicated public tap repository (`simosako/homebrew-tap`) pointing to the Universal macOS `.dmg` assets published by GitHub Releases.
- Strip `com.apple.quarantine` from `zeropane.app` in the Cask's `postflight_steps` hook so `brew install --cask simosako/tap/zeropane` and `brew upgrade --cask zeropane` launch cleanly without requiring users to run `xattr` manually.
- Add a deterministic Cask rendering/update script in `zeropane` (`scripts/render-homebrew-cask.sh` or equivalent) so Cask generation is reproducible, testable locally, and shared with CI.
- Extend `.github/workflows/release.yml` with a follow-up `update-homebrew-tap` job (`needs: package`, tag pushes `v*` only) that reads the newly published Universal `.dmg` version and SHA-256 checksum and commits/pushes the updated `Casks/zeropane.rb` to `simosako/homebrew-tap` via a scoped `HOMEBREW_TAP_TOKEN` secret.
- Update `README.md` to feature `brew install --cask simosako/tap/zeropane` as the primary installation and upgrade method, transparently document that the Cask removes `com.apple.quarantine` for the ad-hoc signed build, and retain the manual `.dmg` instructions as an alternative.

## Capabilities

### New Capabilities

<!-- None. Homebrew Cask distribution extends the existing `oss-distribution` capability. -->

### Modified Capabilities

- `oss-distribution`: Add requirements for custom Homebrew Tap Cask distribution (including transparent post-install quarantine removal and uninstall/zap metadata), automated tag-release Cask updates in GitHub Actions, and updated Homebrew installation guidance in `README.md`.

## Impact

- **Repository files**: `.github/workflows/release.yml`, `scripts/render-homebrew-cask.sh` (new helper), `README.md`.
- **External repository & secrets**: Creates public GitHub repository `simosako/homebrew-tap` (`Casks/zeropane.rb` + minimal `README.md`) and requires configuring a fine-grained GitHub PAT (`HOMEBREW_TAP_TOKEN` with `Contents: Read and write` on `simosako/homebrew-tap`) as a Repository Secret in `simosako/zeropane`.
- **Runtime / binary footprint**: Zero impact on the `zeropane` Rust binary, dependencies, memory, or CPU/GPU usage.
