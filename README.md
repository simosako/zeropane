<p align="center">
  <img src="assets/AppIcon-256.png" width="128" height="128" alt="zeropane icon" />
</p>

<h1 align="center">zeropane</h1>

<p align="center">
  A lightweight, native macOS dual-pane file manager built with Rust and Apple Metal.
</p>

<p align="center">
  English | <a href="README-ja.md">日本語</a>
</p>

---

**zeropane** is a fast, keyboard-first alternative to macOS Finder inspired by Midnight Commander. It pairs two independent directory panes with instant opposite-pane Quick Look previews, built-in SSH/SFTP remote access, and native macOS file operations — while staying lightweight with virtually zero idle CPU and GPU usage.

## Screenshots

### Dual-Pane Workspace
![zeropane dual-pane workspace](assets/screenshot-main.png)

### Opposite-Pane Quick Look Preview
![zeropane Quick Look code preview](assets/screenshot-preview.png)

## Features

- **Dual-Pane Workspace** — Browse two folders side by side and copy or move files directly between panes.
- **Rich Opposite-Pane Quick Look** — Preview files in the opposite pane without losing your place: syntax-highlighted code and text (with toggleable line wrap), Markdown, Mermaid diagrams, diffs, colored logs, images, PDFs, `.zip` archive contents, video and audio playback, plus macOS thumbnails for Office, iWork, RAW, font, and 3D files.
- **SSH / SFTP Remote Access** — Connect to remote servers using your existing `~/.ssh/config` to browse folders, rename, create directories, delete files, transfer items between local and remote panes (or drop files from Finder), bookmark remote locations, and preview remote text and images on demand.
- **Fast, Safe File Operations** — Copy (instant on the same APFS volume), move, rename, create folders, compress and extract `.zip` archives, and move local items safely to the macOS Trash. Includes live progress with cancellation, inline conflict resolution, Undo/Redo for recent changes, and Finder-compatible drag-and-drop and clipboard support.
- **Multi-Selection & macOS Integration** — Select multiple items for batch actions, calculate folder sizes on demand, and use native right-click menus with **Open in Terminal** (supports Terminal, iTerm2, Ghostty, Warp, WezTerm, kitty, Alacritty, and custom apps), **Reveal in Finder**, and **Copy Path**.
- **Effortless Navigation & Bookmarks** — Stay productive with per-pane Back/Forward history, instant in-folder filtering, type-ahead filename jump, editable path bars, independent per-pane sorting, hidden-files toggle, Quick Access and custom bookmarks (also available from the Dock icon right-click menu), and automatic live updates when files change in other apps.
- **Lightweight & Native to macOS** — Built specifically for macOS in Rust with Apple Metal rendering. Handles large folders smoothly and uses virtually zero CPU and GPU while idle or closed in Dock standby.

## Installation (macOS)

### Homebrew (Recommended)

Install zeropane from the [simosako/homebrew-tap](https://github.com/simosako/homebrew-tap) Cask (Homebrew automatically downloads the native Apple Silicon or Intel build for your Mac):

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

> **Note (unsigned build):** zeropane is currently ad-hoc signed without Apple Developer notarization. The Homebrew Cask verifies the release `.dmg` SHA-256 checksum and automatically clears `com.apple.quarantine` on `zeropane.app` during installation so you do not need to run `xattr` manually.

### Manual DMG Download

1. Download the `.dmg` matching your Mac from [GitHub Releases](https://github.com/simosako/zeropane/releases):
   - **Apple Silicon (M-series):** `zeropane-<version>-macos-arm64.dmg`
   - **Intel:** `zeropane-<version>-macos-x86_64.dmg`
2. Open the `.dmg` and drag **zeropane.app** into **Applications**.
3. **First launch (unsigned build):** If macOS Gatekeeper warns that the app cannot be verified, clear the quarantine attribute once from Terminal:

```bash
xattr -dr com.apple.quarantine /Applications/zeropane.app
```

**Requirements:** macOS 13 (Ventura) or later, Apple Silicon (`arm64`) or Intel (`x86_64`).

## Keyboard Shortcuts

### Navigation & Selection

| Shortcut | Action |
| --- | --- |
| `Tab` | Switch active pane (closes Quick Look if open) |
| `↑` / `↓` / `Home` / `End` / `PageUp` / `PageDown` | Move selection cursor (clears multi-selection) |
| `⇧↑` / `⇧↓` | Extend or contract contiguous multi-selection |
| `⌘+Click` / `⇧+Click` | Toggle individual item or select contiguous range |
| Right-click / `⌃+Click` | Open native macOS context menu |
| `⌘A` | Select all visible entries in the active pane (excluding `..`) |
| `Return` | Enter selected directory, open local file / `.app` natively, or preview remote file |
| `Backspace` / `⌘↑` | Navigate to parent directory |
| Type letters | Type-ahead filename jump (case-insensitive, repeated letter cycles) |
| `⌘[` / `⌘]` | Navigate Back / Forward in the active pane's directory history |
| `⇧⌘G` / `⌘L` *(or click pane path)* | Focus inline Go to Folder path editor inside the pane header (`~`, absolute, relative, or `ssh://` paths) |
| `⌘K` | Toggle Connect to Server popover (`~/.ssh/config` hosts or custom SSH target) |

### Preview, Filter & Bookmarks

| Shortcut | Action |
| --- | --- |
| `Space` | Toggle opposite-pane Quick Look preview |
| `⌥Z` | Toggle line wrapping in Quick Look text/code previews (persisted, on by default) |
| `←` / `→` *(in Quick Look)* | Previous / next page in PDF previews, or seek `-5s` / `+5s` in video & audio previews |
| `⇧Space` *(in Quick Look)* | Play / pause video & audio previews |
| `⌘F` | Open inline in-memory quick filter (`↑`/`↓` browse, `Return` open, `⇧Return` focus list, `Esc` clear) |
| `⌘B` | Toggle Bookmarks & Quick Access popover (`↑`/`↓` select, `Return` or `1`–`9` jump, `Backspace` remove, `Esc` close) |
| `⌘D` | Toggle bookmark for the active pane's current directory (local or SSH) |
| `⇧⌘H` / `⇧⌘D` / `⇧⌘O` / `⌥⌘L` / `⇧⌘A` | Jump active pane to Home / Desktop / Documents / Downloads / Applications |
| Dock icon right-click | Open any Quick Access or user-bookmarked folder (local or SSH) in the left pane |
| `Esc` | Cancel an active transfer, `.zip` operation, or folder-size calculation; close Quick Look; clear multi-selection or filter; cancel inline input; or dismiss a banner |

### File Operations

| Shortcut | Action |
| --- | --- |
| `F2` | Inline rename selected file, folder, or `.app` bundle |
| `F5` | Copy selected item(s) to the opposite pane (local ↔ local, local ↔ SSH, SSH ↔ SSH) |
| `F6` | Move selected item(s) to the opposite pane |
| Drag / `⌥+Drag` / `⌘+Drag` | Move or copy single/multi-selected item(s) across panes, into subfolders, or onto `..` (Finder volume rules; `⌥` forces Copy, `⌘` forces Move, `Esc` cancels) |
| Drag out of window | Move, copy, or link (`⌥` Copy, `⌘` Move, `⌥⌘` Alias) local item(s) to macOS Finder, Desktop, or other apps |
| Drop from Finder / macOS apps | Move or copy external items into local panes, or upload into remote SSH panes (`⌥` Copy, `⌘` Move; screenshots and staged promises stay Copy-only) |
| `⇧⌘N` / `F7` | Create a new folder in the active pane |
| `File > Compress` / Right-click `Compress` | Compress selected local item(s) into a Finder-compatible `.zip` (`<stem>.zip` / `Archive.zip`, auto-renamed on collision, `Esc` cancels) |
| `File > Extract` / Right-click `Extract` | Extract selected local `.zip` archive in the active pane with smart unwrapping and non-destructive auto-renaming (`Esc` cancels) |
| `⌃⌘T` | Open the active local directory in the configured macOS terminal (`zeropane > Terminal App…` to switch) |
| `⌥⌘R` | Reveal selected local item(s) in macOS Finder (or open the active directory when no entry is selected) |
| `F8` / `⌘⌫` | Move local item(s) to the macOS Trash, or permanently delete remote SSH item(s) after confirmation |
| `⌘C` | Copy selected item(s) to the clipboard |
| `⌥⌘C` | Copy path(s) of selected item(s) (or current directory) as plain text |
| `⌘V` | Paste-copy clipboard items into the active pane |
| `⌥⌘V` | Paste-move clipboard items into the active pane |
| `⌘Z` / `⇧⌘Z` | Undo / Redo recent local move, rename, or empty new-folder operations |
| `K` / `O` / `S` / `A` / `Esc` *(in conflict banner)* | Keep Both / Overwrite / Skip (batch) / Apply to All (batch) / Cancel |
| `D` / `Esc` *(in remote delete banner)* | Delete Permanently / Cancel |

### View & Window

| Shortcut | Action |
| --- | --- |
| `⇧⌘.` | Toggle dotfiles (hidden files) visibility across both panes |
| `⌃⌘1` / `⌃⌘2` / `⌃⌘3` | Sort active pane by Name / Size / Date Modified (press again to reverse) |
| `⌃⌘S` | Calculate active local folder size on demand (status bar total + immediate subfolder sizes) |
| `⌘U` | Swap left and right panes in place |
| `⇧⌘U` | Match opposite pane to the active pane's current location |
| `⌘R` | Refresh active pane in place (and reload open Quick Look) |
| `⇧⌘R` | Refresh both panes simultaneously |
| `⌘N` | Reopen or bring the zeropane window to the front |
| `⌘Q` / `⌘W` / `⌘M` / `⌘H` | Standard macOS Quit, Close (keeps Dock standby), Minimize, and Hide |

## Building from Source

Requires macOS with Xcode Command Line Tools and a stable Rust toolchain (`rustup`).

```bash
git clone https://github.com/simosako/zeropane.git
cd zeropane
cargo run --release
```

### Packaging a `.app` Bundle and `.dmg` Locally

```bash
# Single-architecture build for Apple Silicon (arm64) or Intel (x86_64)
./scripts/package-macos.sh --arch arm64
./scripts/package-macos.sh --arch x86_64

# Optional Universal binary (.dmg containing both arm64 and x86_64)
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

This software is provided **"AS IS"**, without warranty of any kind, express or implied. Because zeropane performs filesystem operations (copying, moving, renaming, trashing, and deleting files), please keep backups of important data. In no event shall the authors or copyright holders be liable for any data loss, claim, or other damages arising from the use of this software.

## License

Dual-licensed under either of:

- [MIT License](LICENSE-MIT)
- [Apache License, Version 2.0](LICENSE-APACHE)

at your option.
