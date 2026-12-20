# Tasks

## 1. Homebrew Cask Renderer

- [x] 1.1 Update `scripts/render-homebrew-cask.sh` to accept `--sha256-arm64` and `--sha256-x86_64` (replacing `--sha256`), validate both as 64-character hex checksums, and render `Casks/zeropane.rb` with `arch arm: "arm64", intel: "x86_64"`, keyed `sha256 arm: ..., intel: ...`, and URL `https://github.com/simosako/zeropane/releases/download/v#{version}/zeropane-#{version}-macos-#{arch}.dmg`; verify with `bash -n scripts/render-homebrew-cask.sh`, Ruby syntax checking (`ruby -c`) on rendered output, and error-case tests for missing or invalid arguments.

## 2. GitHub Actions Release Workflow

- [x] 2.1 Update `.github/workflows/release.yml` (`package` job) so `v*` tag pushes (and `workflow_dispatch` with default `arch: all`) build both `arm64` and `x86_64` `.dmg` packages via `scripts/package-macos.sh`, verify each binary's Mach-O architecture via `lipo -info` immediately after packaging, verify both `.dmg.sha256` files via `shasum -a 256 -c`, attach the per-architecture `.dmg` and `.sha256` files to the GitHub Release, and export `version`, `sha256_arm64`, and `sha256_x86_64` outputs (keeping `arm64`, `x86_64`, and `universal` available as manual `workflow_dispatch` dry-run options); verify YAML validity with a Python/Ruby YAML parser and inspect all job references.
- [x] 2.2 Update `.github/workflows/release.yml` (`update-homebrew-tap` job) to invoke `./zeropane/scripts/render-homebrew-cask.sh` with `--sha256-arm64` and `--sha256-x86_64` from `needs.package.outputs`; verify the invocation matches the updated renderer CLI flags and outputs a valid `Casks/zeropane.rb`.

## 3. Documentation & Integration Verification

- [x] 3.1 Update `README.md` Manual DMG Download instructions to direct users to `zeropane-<version>-macos-arm64.dmg` (Apple Silicon) or `zeropane-<version>-macos-x86_64.dmg` (Intel) while keeping Homebrew install/upgrade commands intact; verify README instructions match the new release asset filenames and workflow.
- [x] 3.2 Run integration checks: validate the rendered Cask against local Homebrew Cask parsing (if `brew` is available) and run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test` to confirm repository health.

## Workflow follow-up

- Archive `per-arch-macos-distribution` with `openspec-archive-change` once implementation and review are complete to sync `openspec/specs/oss-distribution/spec.md`.
