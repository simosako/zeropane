<p align="center">
  <img src="assets/AppIcon-256.png" width="128" height="128" alt="zeropane icon" />
</p>

<h1 align="center">zeropane</h1>

<p align="center">
  A lightweight, native macOS dual-pane file manager built with Rust and Apple Metal.
</p>

---

**zeropane** is a fast, keyboard-first alternative to macOS Finder inspired by Midnight Commander. It pairs two independent directory panes with instant opposite-pane Quick Look previews, native macOS file operations, and strict low-resource discipline — zero background polling timers and zero idle CPU/GPU redraws at rest.

## Screenshots

### Dual-Pane Workspace
![zeropane dual-pane workspace](assets/screenshot-main.png)

### Opposite-Pane Quick Look Preview
![zeropane Quick Look code preview](assets/screenshot-preview.png)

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

> **Note (unsigned build):** zeropane is currently ad-hoc signed without Apple Developer notarization. The Homebrew Cask verifies the release `.dmg` SHA-256 checksum and automatically clears `com.apple.quarantine` on `zeropane.app` in its `postflight_steps` hook so you do not need to run `xattr` manually.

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

## Features

- **Dual-Pane Browsing** — Browse two independent directories side by side and copy or move files directly across panes.
- **Opposite-Pane Quick Look** — Preview syntax-highlighted source code and plain text (with toggleable line wrapping), scaled images, or file metadata in the opposite pane without losing its directory state.
- **Native File Operations** — Copy (using APFS Copy-on-Write `clonefile` on the same volume with transparent chunked fallback across volumes or non-APFS filesystems), move, Finder-compatible `.zip` compression and smart extraction via macOS `/usr/bin/ditto` (non-destructive auto-renaming, zero partial output on cancel), delayed status-bar progress indicator with safe mid-operation cancellation (`Esc` or `Cancel` button), drag-and-drop (single or multi-selected items in-app and bidirectionally with macOS Finder and other apps using native volume and `⌥`/`⌘`/`⌥⌘` rules with live cursor feedback, keeping screenshots and staged promises Copy-only), inline rename (including APFS case-only renames), create folders, bounded in-memory Undo/Redo (`⌘Z` / `⇧⌘Z`) for recent moves, renames, and empty new folders, resolve destination conflicts inline, use Finder-compatible clipboard copy/paste/move, and delete safely to the macOS Trash.
- **Multi-Selection & Context Menus** — Select multiple items per pane for batch operations and use native macOS right-click context menus (including **Open in Terminal** for pane backgrounds and folder rows with a zero-startup-scan `zeropane > Terminal App…` selector supporting macOS Terminal, iTerm2, Ghostty, Warp, WezTerm, kitty, Alacritty, Rio, Hyper, Tabby, or any custom `.app`, **Reveal in Finder** / **Open in Finder** via `⌥⌘R`, and **Copy Path** / **Copy Folder Path** via `⌥⌘C`).
- **Fast Navigation & Organization** — Navigate with per-pane Back/Forward history, an in-memory quick filter, type-ahead filename jump, Go to Folder path entry, independent per-pane sorting, dotfiles toggle, a Bookmarks & Quick Access popover, and a macOS Dock right-click bookmarks menu that opens folders directly in the left pane.
- **Live Directory Updates** — Automatically refreshes panes and open Quick Look previews on external file changes via native macOS FSEvents.
- **Lightweight & macOS-Native** — Built in Rust (`#![deny(unsafe_code)]`, with FFI confined to a tiny isolated macOS `clonefile(2)` boundary) with Apple Metal rendering, virtualized lists, off-thread filesystem I/O, zero polling loops, low-resource window-closed Dock standby (releasing GPU and watchers until reopened), native `.app`/document launching, and standard macOS menu bar integration.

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
| `Return` | Enter selected directory or launch file / `.app` natively |
| `Backspace` / `⌘↑` | Navigate to parent directory |
| Type letters | Type-ahead filename jump (case-insensitive, repeated letter cycles) |
| `⌘[` / `⌘]` | Navigate Back / Forward in the active pane's directory history |
| `⇧⌘G` / `⌘L` *(or click pane path)* | Focus inline Go to Folder path editor inside the pane header (`~`, absolute, or relative paths) |

### Preview, Filter & Bookmarks

| Shortcut | Action |
| --- | --- |
| `Space` | Toggle opposite-pane Quick Look preview |
| `⌥Z` | Toggle line wrapping in Quick Look text/code previews (persisted, on by default) |
| `⌘F` | Open inline in-memory quick filter (`↑`/`↓` browse, `Return` open, `⇧Return` focus list, `Esc` clear) |
| `⌘B` | Toggle Bookmarks & Quick Access popover (`↑`/`↓` select, `Return` or `1`–`9` jump, `Backspace` remove, `Esc` close) |
| `⌘D` | Toggle bookmark for the active pane's current directory |
| `⇧⌘H` / `⇧⌘D` / `⇧⌘O` / `⌥⌘L` / `⇧⌘A` | Jump active pane to Home / Desktop / Documents / Downloads / Applications |
| Dock icon right-click | Open any Quick Access or user-bookmarked folder in the left pane |
| `Esc` | Cancel an active transfer or `.zip` operation, close Quick Look, clear multi-selection or filter, cancel inline input, or dismiss conflict banner |

### File Operations

| Shortcut | Action |
| --- | --- |
| `F2` | Inline rename selected file, folder, or `.app` bundle |
| `F5` | Copy selected item(s) to the opposite pane |
| `F6` | Move selected item(s) to the opposite pane |
| Drag / `⌥+Drag` / `⌘+Drag` | Move or copy single/multi-selected item(s) across panes, into subfolders, or onto `..` (Finder volume rules; `⌥` forces Copy, `⌘` forces Move, `Esc` cancels) |
| Drag out of window | Move, copy, or link (`⌥` Copy, `⌘` Move, `⌥⌘` Alias) single/multi-selected item(s) to macOS Finder, Desktop, or other apps using native Finder volume and modifier rules |
| Drop from Finder / macOS apps | Move (same volume) or copy (cross-volume / `⌥`; `⌘` forces Move) external files, folders, and `.app` bundles into either pane, a folder row, or `..` with live cursor feedback (screenshots and staged images stay Copy-only) |
| `⇧⌘N` / `F7` | Create a new folder in the active pane |
| `File > Compress` / Right-click `Compress` | Compress selected item(s) into a Finder-compatible `.zip` (`<stem>.zip` / `Archive.zip`, auto-renamed on collision, `Esc` cancels) |
| `File > Extract` / Right-click `Extract` | Extract selected `.zip` archive in the active pane with smart unwrapping and non-destructive auto-renaming (`Esc` cancels) |
| `⌃⌘T` | Open the active pane's current directory in the configured macOS terminal (`zeropane > Terminal App…` to switch) |
| `⌥⌘R` | Reveal selected item(s) in macOS Finder (or open the active pane's current directory when no entry is selected) |
| `F8` / `⌘⌫` | Move selected item(s) to the macOS Trash |
| `⌘C` | Copy selected item(s) to the macOS clipboard |
| `⌥⌘C` | Copy absolute POSIX path(s) of selected item(s) (or current directory) as plain text |
| `⌘V` | Paste-copy clipboard files into the active pane |
| `⌥⌘V` | Paste-move clipboard files into the active pane |
| `⌘Z` / `⇧⌘Z` | Undo / Redo recent move, rename, or empty new-folder operations |
| `K` / `O` / `S` / `A` / `Esc` *(in conflict banner)* | Keep Both / Overwrite / Skip (batch) / Apply to All (batch) / Cancel |

### View & Window

| Shortcut | Action |
| --- | --- |
| `⇧⌘.` | Toggle dotfiles (hidden files) visibility across both panes |
| `⌃⌘1` / `⌃⌘2` / `⌃⌘3` | Sort active pane by Name / Size / Date Modified (press again to reverse) |
| `⌃⌘S` | Calculate active pane folder size on demand (status bar total + immediate subfolder sizes) |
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

This software is provided **"AS IS"**, without warranty of any kind, express or implied. Because zeropane performs filesystem operations (copying, moving, renaming, and trashing files), please keep backups of important data. In no event shall the authors or copyright holders be liable for any data loss, claim, or other damages arising from the use of this software.

## License

Dual-licensed under either of:

- [MIT License](LICENSE-MIT)
- [Apache License, Version 2.0](LICENSE-APACHE)

at your option.
