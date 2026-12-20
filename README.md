<p align="center">
  <img src="assets/AppIcon-256.png" width="128" height="128" alt="zeropane icon" />
</p>

<h1 align="center">zeropane</h1>

<p align="center">
  A lightweight, native macOS dual-pane file manager built with Rust and Apple Metal.
</p>

---

**zeropane** is a fast, keyboard-first alternative to macOS Finder inspired by Midnight Commander. It pairs two independent directory panes with instant opposite-pane Quick Look previews, native macOS file operations, and strict low-resource discipline (zero background polling timers and zero idle GPU/CPU redraws at rest).

## Features

- **Midnight Commander-style dual panes** — Browse two independent directories side by side, switch focus with `Tab` or mouse click, and copy/move files directly across panes.
- **Opposite-pane Quick Look (`Space`)** — Preview source code with syntax highlighting, scaled images, or concise file/folder metadata in the opposite pane without losing its directory state.
- **Native macOS file workflows, context menus & batch operations** — Per-pane multi-selection (`⇧↑` / `⇧↓`, `⌘+Click`, `⇧+Click`, `⌘A`), native macOS right-click / `⌃+Click` context menus (single entry, multi-selection batch, and pane empty-area actions with `Sort By` submenu), recursive single or batch copy (`F5`) and move (`F6`), inline new folder creation (`⇧⌘N` / `F7`), Finder-compatible clipboard copy/paste/move (`⌘C` / `⌘V` / `⌥⌘V`), inline destination conflict resolution (`Keep Both` / `Overwrite` / `Skip` / `Apply to All` / `Cancel`), and safe `NSFileManager` Trash deletion (`F8` / `⌘⌫`).
- **Fast keyboard navigation, bookmarks popover, history, quick filter & per-pane sorting** — On-demand dark Bookmarks popover (`⌘B` or top-bar button) with macOS Quick Access (`Home`, `Desktop`, `Documents`, `Downloads`, `Applications`, `/Volumes`), user-saved bookmarks (`⌘D`), `1`–`9` instant jumps, Finder-standard Go shortcuts (`⇧⌘H`, `⇧⌘D`, `⇧⌘O`, `⌥⌘L`, `⇧⌘A`), lightweight atomic state persistence (`~/Library/Application Support/zeropane/state.conf`), per-pane Back/Forward directory history (`⌘[` / `⌘]` and pane header buttons), inline in-memory quick filter (`⌘F`), inline filename rename (`F2`) with Finder-style base-name pre-selection and APFS case-only rename support, Go to Folder (`⇧⌘G` / `⌘L`), independent per-pane sorting by Name/Size/Date Modified (`⌃⌘1` / `⌃⌘2` / `⌃⌘3` or column header clicks), dotfiles visibility toggle (`⇧⌘.`), manual pane refresh (`⌘R` / `⇧⌘R`), and timer-free type-ahead filename selection.
- **Lightweight by design & live macOS FSEvents** — Pure Rust (`#![forbid(unsafe_code)]`), GPU-rendered via Apple Metal with virtualized directory rows, off-thread filesystem I/O, event-driven non-recursive macOS FSEvents live directory refresh (automatically updating panes and open Quick Look previews on external file changes with zero polling loops while deferring during inline edits), and zero idle redraws when settled.
- **macOS-only native integration** — Launches `.app` bundles and documents natively, respects standard macOS shortcuts (`⌘Q`, `⌘W`, `⌘M`, `⌘H`), and integrates with the macOS menu bar and standard About panel.

## Screenshots

### Dual-Pane Workspace
![zeropane dual-pane workspace](assets/screenshot-main.png)

### Opposite-Pane Quick Look Preview
![zeropane Quick Look code preview](assets/screenshot-preview.png)

## Keyboard Shortcuts

| Shortcut | Action |
| --- | --- |
| `Tab` | Switch active pane (closes Quick Look if open) |
| `↑` / `↓` / `Home` / `End` / `PageUp` / `PageDown` | Move selection cursor (clears multi-selection) |
| `⇧↑` / `⇧↓` | Extend or contract contiguous multi-selection |
| `⌘+Click` / `⇧+Click` | Toggle individual item or select contiguous range |
| Right-click / `⌃+Click` | Open native macOS context menu (single entry, multi-selection batch, or pane background) |
| `⌘A` | Select all visible entries in the active pane (excluding `..`) |
| `Return` | Enter selected directory or launch file / `.app` natively |
| `Backspace` / `⌘↑` | Navigate to parent directory |
| Type letters | Type-ahead filename jump (case-insensitive, repeated letter cycles) |
| `Space` | Toggle opposite-pane Quick Look preview |
| `Esc` | Close Quick Look, clear multi-selection, clear quick filter, cancel inline rename / new folder / path jump, or dismiss conflict banner |
| `F2` | Inline rename selected file, folder, or `.app` bundle |
| `F5` | Copy selected item(s) to the opposite pane |
| `F6` | Move selected item(s) to the opposite pane |
| `⇧⌘N` / `F7` | Create a new folder in the active pane |
| `F8` / `⌘⌫` | Move selected item(s) to the macOS Trash |
| `⌘C` | Copy selected item(s) to the macOS clipboard |
| `⌘V` | Paste-copy clipboard files into the active pane |
| `⌥⌘V` | Paste-move clipboard files into the active pane |
| `K` / `O` / `S` / `A` / `Esc` *(in conflict banner)* | Keep Both / Overwrite / Skip (batch) / Apply to All (batch) / Cancel |
| `⌘[` / `⌘]` | Navigate Back / Forward in the active pane's directory history |
| `⌘B` | Toggle on-demand Bookmarks & Quick Access popover (`↑`/`↓` select, `Return` or `1`–`9` jump, `Backspace` remove bookmark, `Esc` close) |
| `⌘D` | Toggle bookmark for the active pane's current directory |
| `⇧⌘H` / `⇧⌘D` / `⇧⌘O` / `⌥⌘L` / `⇧⌘A` | Jump active pane directly to Home / Desktop / Documents / Downloads / Applications |
| `⌘F` | Open inline in-memory quick filter for the active pane (`↑`/`↓` browse, `Return` open, `⇧Return` focus list, `Esc` clear) |
| `⇧⌘.` | Toggle dotfiles (hidden files) visibility across both panes |
| `⌃⌘1` / `⌃⌘2` / `⌃⌘3` | Sort active pane by Name / Size / Date Modified (press again to reverse) |
| `⌘R` | Refresh active pane in place (and reload open Quick Look) |
| `⇧⌘R` | Refresh both panes simultaneously |
| `⇧⌘G` / `⌘L` | Focus inline Go to Folder path bar (`~`, absolute, or relative paths) |
| `⌘Q` / `⌘W` / `⌘M` / `⌘H` | Standard macOS Quit, Close, Minimize, and Hide |

## Installation (macOS)

### Homebrew (Recommended)

Install zeropane from the [simosako/homebrew-tap](https://github.com/simosako/homebrew-tap) Cask:

```bash
brew install --cask simosako/tap/zeropane
```

On Homebrew 7+, confirm the one-time prompt to trust the `simosako/tap/zeropane` cask.

To upgrade or uninstall later:

```bash
brew upgrade --cask zeropane
brew uninstall --cask zeropane
# Or also remove saved bookmarks and preferences:
brew uninstall --cask --zap zeropane
```

> **Note (unsigned build):** zeropane is currently ad-hoc signed without Apple Developer notarization. The Homebrew Cask verifies the release `.dmg` SHA-256 checksum and automatically clears `com.apple.quarantine` on `zeropane.app` in its `postflight_steps` hook so you do not need to run `xattr` manually.

### Manual DMG Download

1. Download the latest `zeropane-<version>-macos-universal.dmg` from [GitHub Releases](https://github.com/simosako/zeropane/releases).
2. Open the `.dmg` and drag **zeropane.app** into **Applications**.
3. **First launch (unsigned build):** If macOS Gatekeeper warns that the app cannot be verified, clear the quarantine attribute once from Terminal:

```bash
xattr -dr com.apple.quarantine /Applications/zeropane.app
```

**Requirements:** macOS 13 (Ventura) or later, Apple Silicon (`arm64`) or Intel (`x86_64`).

## Building from Source

Requires macOS with Xcode Command Line Tools and a stable Rust toolchain (`rustup`).

```bash
git clone https://github.com/simosako/zeropane.git
cd zeropane
cargo run --release
```

### Packaging a `.app` Bundle and `.dmg` Locally

```bash
# Single-architecture build matching Apple Silicon
./scripts/package-macos.sh --arch arm64

# Universal binary (.dmg for both arm64 and x86_64)
rustup target add aarch64-apple-darwin x86_64-apple-darwin
./scripts/package-macos.sh --arch universal
```

Packaged artifacts (`zeropane.app`, `.dmg`, and `.dmg.sha256`) are written to `dist/`.

### Running Checks

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

## Disclaimer

This software is provided **"AS IS"**, without warranty of any kind, express or implied. Because zeropane performs filesystem operations (copying, moving, renaming, and trashing files), please keep backups of important data. In no event shall the authors or copyright holders be liable for any data loss, claim, or other damages arising from the use of this software.

## License

Dual-licensed under either of:

- [MIT License](LICENSE-MIT)
- [Apache License, Version 2.0](LICENSE-APACHE)

at your option.
