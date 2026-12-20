# Design

## Context

See [proposal.md](proposal.md) for motivation. Currently, `.github/workflows/release.yml` builds a Universal macOS `.dmg` (`zeropane-<version>-macos-universal.dmg`) and `.dmg.sha256` on `v*` tag pushes via `scripts/package-macos.sh --arch universal` and attaches both to a GitHub Release. Because zeropane is ad-hoc signed without paid Apple Developer Program notarization:
- Official `homebrew/cask` rejects unsigned/unnotarized apps.
- Modern Homebrew (5.x–7.x) removed `--no-quarantine` and unconditionally attaches `com.apple.quarantine` to downloaded Casks and propagates it to installed `.app` bundles.

## Goals / Non-Goals

**Goals:**
- Allow macOS users to install and upgrade zeropane with a single Homebrew command (`brew install --cask simosako/tap/zeropane` / `brew upgrade --cask zeropane`) with no manual `xattr` step.
- Keep Cask generation deterministic and testable in the main `zeropane` repository via a standalone script.
- Automate `Casks/zeropane.rb` updates on every `v*` tag release with least-privilege credentials and clean failure isolation from GitHub Release publishing.
- Bootstrap `simosako/homebrew-tap` immediately with the currently published `v0.2.1` release and verify end-to-end local installation on macOS with Homebrew 7.x.

**Non-Goals:**
- Submitting to official `homebrew/cask` (requires paid Apple Developer ID signing and notarization).
- Building zeropane from source as a Homebrew Formula (Rust + Rune/wgpu compilation is too heavy for end users).
- Adding auto-update logic inside the `zeropane` binary itself (Homebrew manages upgrades cleanly with zero runtime overhead).

## Decisions

### 1. Dedicated Tap Repository (`simosako/homebrew-tap`)
- **Decision:** Host `Casks/zeropane.rb` in a separate public repository `simosako/homebrew-tap` rather than inside `simosako/zeropane` or `simosako/homebrew-zeropane`.
- **Rationale:** Matches Homebrew's standard short-tap convention (`simosako/tap/zeropane`), avoids polluting `zeropane`'s commit history with automated tap bumps, avoids forcing `brew tap` to clone `zeropane`'s source/assets history, and allows hosting future tools in the same tap.
- **Alternatives considered:**
  - `simosako/homebrew-zeropane`: single-purpose repo, redundant command `simosako/zeropane/zeropane`.
  - Storing `Casks/` inside `simosako/zeropane`: requires full URL tap syntax and mixes release automation commits into app source history.

### 2. Quarantine Removal in Cask `postflight_steps`
- **Decision:** Declare `depends_on macos: :ventura` and clear `com.apple.quarantine` on `"{{appdir}}/zeropane.app"` inside a declarative `postflight_steps` stanza:
  ```ruby
  postflight_steps do
    run "/usr/bin/xattr",
        args: ["-dr", "com.apple.quarantine", "{{appdir}}/zeropane.app"]
  end
  ```
- **Rationale:** Verified live against Homebrew `7.0.21`: both `depends_on macos: ">= :ventura"` and legacy `postflight do ... end` emit deprecation warnings on every `install`/`uninstall`, whereas `depends_on macos: :ventura` and `postflight_steps` run cleanly inside Homebrew's sandbox with zero warnings while expanding `{{appdir}}` properly for custom `--appdir` targets.
- **Transparency:** `README.md` explicitly states that zeropane is ad-hoc signed and that the Cask strips `com.apple.quarantine` during installation.
- **Alternatives considered:**
  - Legacy `postflight` block: emits deprecation warnings on current Homebrew 7.x.
  - `caveats` only (manual `xattr`): leaves first-time friction that the user explicitly wants to eliminate.

### 3. Shared Renderer Script (`scripts/render-homebrew-cask.sh`)
- **Decision:** Add a small POSIX/bash script `scripts/render-homebrew-cask.sh` in `simosako/zeropane` accepting `--version <X.Y.Z>` and `--sha256 <64-hex>` (plus optional `--output <path>`).
- **Rationale:** Single source of truth for the Cask template. Avoids brittle inline `sed`/`perl` regex mutations against the tap repo, validates inputs strictly before writing, and can be unit/smoke-tested locally (`ruby -c` and `brew install` test) before CI runs.

### 4. Decoupled Downstream Release Job (`update-homebrew-tap`)
- **Decision:** Keep `package` in `.github/workflows/release.yml` responsible for building, verifying, and publishing the GitHub Release, exporting `version` and `sha256` as job outputs. Add a separate downstream job `update-homebrew-tap` (`needs: package`, `runs-on: ubuntu-latest`, `if: startsWith(github.ref, 'refs/tags/v')`).
- **Rationale:**
  - **Failure isolation:** If `HOMEBREW_TAP_TOKEN` expires or push fails, the GitHub Release `.dmg` is already published and only `update-homebrew-tap` needs to be re-run.
  - **Runner efficiency:** Updating a text file and pushing to Git does not require a macOS runner; `ubuntu-latest` avoids `macos-15` runner queue contention and completes in seconds.
  - **Idempotency:** If `Casks/zeropane.rb` is already up to date (e.g., on manual re-run), exit cleanly without creating an empty commit.
  - **Security:** Uses a fine-grained PAT (`HOMEBREW_TAP_TOKEN`) scoped solely to `simosako/homebrew-tap` (`Contents: Read and write`), never exposing broad account-wide credentials. Note that GitHub Actions cannot read a secret directly in a job-level `if:` without checking inside a step, so the job checks whether `HOMEBREW_TAP_TOKEN` is non-empty inside its first step and fails clearly with remediation guidance if missing.

## Risks / Trade-offs

- **[Homebrew 7.x non-official tap trust prompt]** → Newer Homebrew versions may ask users to trust third-party taps (`brew trust`) or confirm on first tap. Mitigation: test with local Homebrew `7.0.21` during apply and document any required command in `README.md` if observed.
- **[Future Homebrew runtime deprecation of `postflight`]** → Homebrew is migrating official casks toward `postflight_steps`. Mitigation: keep the Cask template centralized in `scripts/render-homebrew-cask.sh` so migrating the stanza later is a one-line change propagated automatically on the next release.
- **[Fine-grained PAT expiration]** → GitHub fine-grained PATs have an expiration date. Mitigation: isolate `update-homebrew-tap` as a separate job so releases still publish cleanly, fail loudly with a clear message if `HOMEBREW_TAP_TOKEN` is missing/rejected, and allow re-running the failed job after token rotation.
- **[Gatekeeper / ad-hoc signing perception]** → Stripping `com.apple.quarantine` bypasses Gatekeeper for an unsigned binary. Mitigation: verify `.dmg` SHA-256 via Homebrew, clearly disclose ad-hoc signing and quarantine removal in `README.md` and `simosako/homebrew-tap/README.md`, and keep the door open for Apple Developer notarization later.

## Migration Plan

1. Create `scripts/render-homebrew-cask.sh` and update `.github/workflows/release.yml` and `README.md` in `simosako/zeropane`.
2. Create public repository `simosako/homebrew-tap` with `README.md` and initial `Casks/zeropane.rb` rendered from the live `v0.2.1` release's Universal `.dmg` SHA-256.
3. Verify end-to-end on local macOS (`brew tap`, `brew install --cask simosako/tap/zeropane`, confirm `com.apple.quarantine` is absent, confirm app launches, then verify `brew uninstall --cask zeropane`).
4. Guide the user through creating the scoped fine-grained PAT and saving it as `HOMEBREW_TAP_TOKEN` in `simosako/zeropane` repository secrets (since creating a PAT requires interactive GitHub authentication/browser approval by the repository owner).
5. On the next `v*` tag release, `update-homebrew-tap` updates `simosako/homebrew-tap` automatically.
