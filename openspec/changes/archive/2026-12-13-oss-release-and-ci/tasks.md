# Tasks

## 1. Dual OSS Licensing, Cargo Metadata, and `.gitignore`

- [x] 1.1 Add `LICENSE-MIT` (copyright `Akira Shimosako`) and `LICENSE-APACHE` (Apache License 2.0), update `Cargo.toml` package metadata (`license = "MIT OR Apache-2.0"`, `authors`, `repository`, `homepage`, `readme`, `keywords`, `categories`), and add `/dist/` to `.gitignore`; verify with `cargo metadata --no-deps --format-version 1` and `cargo check`.

## 2. Deterministic Screenshots and Public `README.md`

- [x] 2.1 Generate `assets/screenshot-main.png` (`--scene default`) and `assets/screenshot-preview.png` (`--scene preview-code`) via Rune's headless `--snap` renderer and author an English OSS `README.md` covering features, screenshots, full keyboard shortcut reference, macOS `.dmg` installation (including unsigned Gatekeeper guidance), building from source, local `.dmg` packaging, and dual-licensing; verify by visually inspecting both screenshots and checking all relative asset links exist.

## 3. Reproducible macOS `.app` and `.dmg` Packaging Script

- [x] 3.1 Create executable `scripts/package-macos.sh` supporting `--arch universal|arm64|x86_64`, `--out-dir`, `--version`, `--skip-dmg`, and `--binary` (assembling `zeropane.app`, `AppIcon.icns`, versioned `Info.plist` linted with `plutil -lint`, ad-hoc `codesign`, `lipo` Universal merge, compressed `.dmg` with `/Applications` symlink, and `.sha256` checksum); verify script syntax (`bash -n scripts/package-macos.sh`) and run an end-to-end packaging check (`./scripts/package-macos.sh --arch arm64` + `codesign --verify` + `shasum -a 256 -c`), then clean up temporary `dist/` outputs.

## 4. GitHub Actions CI and Tag-Triggered Release Workflows

- [x] 4.1 Create `.github/workflows/ci.yml` (`macos-15` `fmt`, `clippy`, `test` on `main` pushes and PRs) and `.github/workflows/release.yml` (`v*` tag + `workflow_dispatch` Universal macOS `.dmg` build, version-tag verification, `lipo -info` check, and GitHub Release upload); validate both YAML files cleanly with `ruby -ryaml`.

## 5. End-to-End Verification

- [x] 5.1 Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `rune check`, headless Rune verification (`--scene default` confirming `at-rest frames 0`), and `codegraph sync`.
