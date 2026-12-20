# Tasks

## 1. Deterministic Homebrew Cask Renderer

- [x] 1.1 Create `scripts/render-homebrew-cask.sh` accepting `--version <X.Y.Z>`, `--sha256 <64-hex>`, and optional `--output <path>`, with strict input validation and `Casks/zeropane.rb` generation (Universal `.dmg` URL, `depends_on macos: :ventura`, `app "zeropane.app"`, `postflight_steps` removing `com.apple.quarantine` from `"{{appdir}}/zeropane.app"`, and `zap` for `~/Library/Application Support/zeropane`). Verify by running the script with sample and invalid inputs, checking exit codes, and validating generated Ruby syntax with `ruby -c`.

## 2. GitHub Actions Release Automation

- [x] 2.1 Update `.github/workflows/release.yml` so the `package` job exports `version` and `sha256` job outputs on `v*` tag pushes and add a decoupled downstream `update-homebrew-tap` job (`needs: package`, `runs-on: ubuntu-latest`, `if: startsWith(github.ref, 'refs/tags/v')`) that checks `HOMEBREW_TAP_TOKEN`, checks out `simosako/homebrew-tap`, runs `scripts/render-homebrew-cask.sh` into `Casks/zeropane.rb`, and commits/pushes only when the file changed. Verify YAML structure and logic with Python YAML parsing and confirm `workflow_dispatch` dry runs still skip both GitHub Release publishing and tap updates.

## 3. Custom Tap Bootstrap & Documentation

- [x] 3.1 Create public GitHub repository `simosako/homebrew-tap` containing `README.md` and `Casks/zeropane.rb` rendered from the live `v0.2.1` release's `zeropane-0.2.1-macos-universal.dmg.sha256`. Verify the repository and `Casks/zeropane.rb` exist on GitHub and match the published `v0.2.1` SHA-256.
- [x] 3.2 Verify real Homebrew installation on local macOS (`brew install --cask simosako/tap/zeropane`, noting any `brew trust` prompt on Homebrew 7.x), confirm `xattr -p com.apple.quarantine /Applications/zeropane.app` reports no quarantine attribute, confirm `zeropane.app` launches cleanly, and verify `brew uninstall --cask zeropane` cleans up properly.
- [x] 3.3 Update `README.md` in `simosako/zeropane` to document Homebrew installation (`brew install --cask simosako/tap/zeropane`, plus `brew trust` guidance if required by Homebrew 7.x) and upgrade (`brew upgrade --cask zeropane`), transparently disclose that the Cask clears `com.apple.quarantine` for the ad-hoc signed build, and retain the manual `.dmg` installation instructions as an alternative. Verify all commands and links in `README.md` match the verified tap setup.

## 4. Final Quality & Secret Setup Handoff

- [x] 4.1 Run repository checks (`cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`) and `openspec validate homebrew-cask-distribution --strict` to confirm everything passes cleanly.
- [x] 4.2 Provide clear step-by-step instructions for creating the fine-grained PAT (`Contents: Read and write` on `simosako/homebrew-tap`) and saving it as `HOMEBREW_TAP_TOKEN` in `simosako/zeropane` Actions secrets (or verify if already set via `gh secret list`).

## Workflow follow-up

- Archive the `homebrew-cask-distribution` change after user review and commit/push the changes.
