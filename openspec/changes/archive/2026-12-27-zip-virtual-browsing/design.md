# Design

## Context

`zeropane` already provides:
- A generic `Location` abstraction (`src/location.rs`, currently `Local(PathBuf)` and `Ssh(RemotePath)`) wired across `PaneState`, history stacks, selection sets, sorting, filtering, inline path editing, and `Copy Path`.
- A pure-Rust, zero-dependency ZIP/ZIP64 Central Directory parser (`src/zip_index.rs`) shared by Quick Look archive previews (`src/preview/zip.rs`) and `ditto`-backed extraction prechecks (`src/archive.rs`).
- Event-driven non-recursive macOS FSEvents watching (`src/watcher.rs`) for the two open panes.

See `proposal.md` for user motivation and capability scope. This change establishes Phase 1 of virtual `.zip` support—read-only browsing, safe Central Directory indexing/caching, UI presentation, and strict read-only guards—so Phase 2 (`zip-selective-extract-and-preview`) can layer `rune-deflate` streaming extraction and bounded in-memory Quick Look previews onto the exact same `Location::Zip` and `src/zip_fs.rs` foundation without reworking navigation or state models.

## Goals / Non-Goals

**Goals:**
- Represent single-layer local `.zip` locations cleanly in `Location::Zip(ZipPath)` so existing pane features (independent left/right state, history, sort, quick filter, type-ahead, multi-selection, path jump, `Copy Path`) work uniformly.
- Parse Central Directory metadata once per open archive off the UI thread with zero payload decompression and bounded memory (`16 MiB` CD cap, `100,000` entry cap, at most 2 cached archive indexes).
- Guarantee path safety (no `..` traversal, no NUL bytes, no symlink dereferencing) and archive-change coherence via FSEvents on the archive's parent directory.
- Keep `#![deny(unsafe_code)]`, zero new crate dependencies, and zero idle CPU/GPU redraws.

**Non-Goals:**
- Decompressing entry payloads, selective file/folder extraction (`F5` / D&D / `⌘C`→`⌘V`), or in-archive text/image Quick Look rendering (all deferred to Change 2: `zip-selective-extract-and-preview`).
- Modifying `.zip` archives in place (no rename, delete, paste, or create inside `.zip`).
- Nested `.zip`-inside-`.zip` browsing or browsing `.zip` files hosted on remote SSH panes.
- Bookmarking (`⌘D`) or restoring `.zip`-interior locations across app restarts (`state.conf` continues storing only local and `ssh://` locations).

## Decisions

### 1. `Location::Zip(ZipPath)` Representation (`src/location.rs`)
Define:
```rust
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ZipPath {
    /// Absolute local filesystem path to the enclosing `.zip` file.
    pub archive: PathBuf,
    /// Normalized archive-internal POSIX path without leading or trailing `'/'`
    /// (`""` represents the archive root; `"src/ui"` represents `/src/ui`).
    pub inner_path: String,
}
```
And add `Location::Zip(ZipPath)`.
- **Navigation semantics**:
  - `ZipPath::parent_location(&self) -> Location`:
    - When `inner_path` is empty (archive root): returns `Location::Local(archive.parent().unwrap_or(Path::new("/")).to_path_buf())`, and ascending passes `select_child_name = archive.file_name()` so the `.zip` file is automatically re-selected in its parent local directory.
    - When `inner_path` has a slash (e.g. `"src/ui"`): returns `Location::Zip(ZipPath { archive, inner_path: "src" })` with `select_child_name = Some("ui")`.
    - When `inner_path` is a top-level folder (e.g. `"src"`): returns `Location::Zip(ZipPath { archive, inner_path: "" })` with `select_child_name = Some("src")`.
  - `Location::posix_path_string()` / `to_editor_string()`: `<archive>/<inner_path>` (or `<archive>` at archive root), making `Copy Path` (`⌥⌘C`) and inline path jump natural and unambiguous.
  - `Location::header_path_label()`: `"/"` at archive root, or `format!("/{}", inner_path)` inside subdirectories, paired with the `[ZIP] <archive.zip>` pane header badge.
- **Alternative considered**: Encoding virtual `.zip` paths as magic strings inside `Location::Local` (e.g., `archive.zip!/sub`). Rejected because string-sentinel paths collide with legitimate filenames containing `!` or `.zip` directory names and would force ad-hoc checks across local filesystem operations. A dedicated `Location::Zip` enum variant gives compile-time exhaustiveness checking across every match site in `zeropane`.

### 2. Extended Shared Central Directory Metadata (`src/zip_index.rs`)
Extend `ZipIndexEntry` (keeping existing Quick Look and `archive.rs` callers lightweight and unchanged in behavior) with fields already present in the 46-byte Central Directory header and extra fields:
- `compression_method: u16` (header offset +10)
- `crc32: u32` (header offset +16)
- `local_header_offset: u64` (header offset +42, resolved via ZIP64 extra field when `u32::MAX`, plus `sfx_delta`)
- `modified: Option<SystemTime>` (from ZIP Extended Timestamp extra field `0x5455` when present, falling back to MS-DOS date/time at header offsets +12..+16)
- `unix_mode: Option<u32>` (top 16 bits of `external_attrs` when `host_os` is Unix `3` or macOS `19`)
- `is_symlink: bool` (`unix_mode` file type bits `0o170_000 == 0o120_000`)

Parsing these fields during the existing single pass over the Central Directory adds zero extra I/O and prepares `src/zip_index.rs` directly for Change 2's single-entry payload reader.

### 3. Virtual Tree Builder & Bounded 2-Slot Index Cache (`src/zip_fs.rs`)
Create `src/zip_fs.rs` (`#![deny(unsafe_code)]`) owning:
- **Path normalization (`normalize_zip_entry_path`)**:
  - Replace `\` with `/`.
  - Strip leading `/` and `./` segments; strip trailing `/`.
  - Reject any path containing a `..` component, empty internal components (`a//b` collapsed safely or rejected), or `\0`.
- **Virtual tree indexing (`ZipArchiveIndex`)**:
  - Read the Central Directory with `VIRTUAL_CD_MAX_BYTES = 16 * 1024 * 1024` (16 MiB) and `VIRTUAL_MAX_ENTRIES = 100_000`.
  - Build a compact map of `dir_path -> Vec<ZipVirtualNode>` (sorted deterministically) storing each child's name, whether it is a virtual directory, uncompressed/compressed sizes, compression method, encrypted flag, modified time, unix mode, symlink flag, and `local_header_offset`/`crc32` for Change 2.
  - Automatically synthesize missing intermediate directories when an archive only lists leaf files (e.g. `a/b/c.txt` creates virtual directories `a` and `a/b`).
  - Handle duplicate entries cleanly (last Central Directory entry wins for files, matching `unzip`/`ditto`; a directory and file sharing a normalized path prefers the explicit directory or preserves deterministic disambiguation without panicking).
  - Never follow symlinks: symlink entries have `EntryKind::File` and `is_symlink = true`.
- **Bounded cache (`ZipIndexCache`, wrapped in `Arc<Mutex<...>>` on `AppState`)**:
  - Fingerprint: `(PathBuf, u64 /* len */, Option<SystemTime> /* mtime */)` from `fs::metadata(&archive)`.
  - Retains at most **2** active archives (matching zeropane's 2 panes), keyed by active pane references.
  - Navigating between subdirectories inside the same `.zip` checks `fs::metadata` (single `stat`) or serves directly from the cached `Arc<ZipArchiveIndex>` off the UI thread, avoiding re-parsing the Central Directory.
  - `reconcile_zip_caches()` (mirroring `reconcile_ssh_sessions()`) drops any cached archive not referenced by either pane (keeping archives referenced by a pane shadowed behind opposite-pane Quick Look), and `clear()` runs on `⌘W` standby and `⌘Q` quit.
- **Alternative considered**: Re-parsing the `.zip` Central Directory on every subdirectory navigation. Rejected because archives with 10k–50k entries would incur unnecessary repeated disk reads and allocations on every `Enter`/`Backspace`. A 2-slot fingerprint-validated cache keeps memory strictly bounded while making inner-archive navigation instantaneous.

### 4. Entering `.zip`, Pane Listing, and `DirEntry` Metadata
- Add optional archive metadata (`zip_meta: Option<ZipEntryMeta>`) on `DirEntry` (or look it up from the cached `ZipArchiveIndex` in `AppState` when opening Quick Look).
  - **Preferred**: Keep `DirEntry` lean (`size_bytes = Some(uncompressed_size)` for files, `None` for virtual directories; `modified`, `is_symlink`, `path = Location::Zip(...)`) and query rich metadata (`compressed_size`, `compression_method`, `encrypted`, `unix_mode`) on demand from `ZipArchiveIndex` when Quick Look previews a `Location::Zip` entry! This keeps every `DirEntry` small across all local/SSH/ZIP panes with zero per-row memory bloat.
- Entering a local `.zip` file (`activate_selected` in `src/app/input.rs`):
  - When `entry.is_local() && archive::is_zip_entry(&entry)`:
    - Validate/open off the UI thread via a dedicated pre-check or `navigate_pane` flow: wait—if a user hits `Return` on a corrupt `.zip` file, we want the pane to stay on the current directory and show a status error rather than flashing into an error pane!
    - So `enter_zip_archive(side, archive_path, tx)` spawns a background check/index load (with generation fencing so rapid cursor moves discard stale attempts): on `Ok(index)` it caches the index and transitions the pane into `Location::Zip(ZipPath::root(archive_path))` (recording Back history); on `Err(msg)` it leaves the pane untouched and sets `status_notice = Some(...)`.
    - Navigating via Back/Forward history (`⌘[`/`⌘]`) or `⌘R` refresh into a `Location::Zip` uses `navigate_pane` directly and surfaces the standard recoverable pane `PaneLoadState::Error` if the archive was deleted or corrupted externally (so `..` / `Backspace` / Back history can still exit cleanly).

### 5. FSEvents Watching for Open `.zip` Panes (`src/watcher.rs`)
- Extend `sync_directory_watcher()` so that when a pane's `cwd` is `Location::Zip(zip_path)`:
  - Watch `zip_path.archive.parent()` (non-recursive), recording the watched target archive filename/path (or filtering on direct parent directory changes).
  - When an FSEvents notification fires for that parent directory, trigger the pane's standard quiet in-place refresh (`refresh_pane_quiet`), which checks `(len, mtime)` on the worker thread:
    - If `(len, mtime)` is unchanged (e.g., an unrelated sibling file in the same folder changed), return immediately as a no-op with **zero re-parse and zero UI redraw**!
    - If `(len, mtime)` changed, invalidate the cache entry, re-parse the Central Directory, and update the virtual listing (if the current `inner_path` vanished, surface a concise recoverable error or fall back cleanly).
    - If the `.zip` file was deleted/renamed away, evict the cache and show a concise recoverable error state where `..` / `Backspace` exits to the parent local folder.

### 6. Inline Path Editor (`⇧⌘G` / `⌘L`) Behavior in `.zip` Panes
When editing the path of a `.zip` pane:
- Prefill `<archive_path>` (at root) or `<archive_path>/<inner_path>` (in a subdir).
- On submit:
  1. `ssh://...` → connect SSH pane (existing path).
  2. Absolute local path or `~/...` or `file://...`:
     - If it starts with `<current_archive>/` (or equals `<current_archive>`): resolve the suffix as an internal virtual directory inside the open archive (error if that virtual directory does not exist).
     - Otherwise resolve as a standard local path via `fs::resolve_jump_path` (allowing clean escape back to any local folder).
  3. Relative path (no leading `/`, `~`, or scheme):
     - Resolve relative to `current_zip.inner_path` inside the active archive (`..` ascending out of archive root resolves to `archive.parent()`).

### 7. UI Chrome, Context Menus, and Read-Only Guards
- **Pane Header (`src/ui/pane.rs`)**:
  - Render a compact `[ZIP]` badge + truncated archive filename (`archive.zip`) with the same visual height/radius/border styling as the `[SSH]` badge, followed by `/` or `/<inner_path>`.
- **Status Bar (`src/ui/mod.rs`)**:
  - When active pane is `Location::Zip`, show read-only hints (`Read-only ZIP`, `[Tab] Switch Pane`, `[Space] Quick Look`, `[Backspace] Exit` / `Up`) instead of `[F5] Copy`, `[F6] Move`, `[F8 / ⌘⌫] Trash`.
- **Context Menus (`src/app/input.rs`)**:
  - Local `.zip` row: `Open` (`enter`, enters virtual `.zip`), `Open with Default App` (`CTX_OPEN_DEFAULT_APP`, calls `tx.open_path`), `Quick Look` (`space`), `Reveal in Finder`, `Rename`, `Copy/Move to Opposite Pane`, `Extract`, `Copy`, `Copy Path`, `Move to Trash`.
  - `.zip` pane single row: `Open` (directories only), `Quick Look`, `Copy Path`, `Refresh`, `Exit Archive`.
  - `.zip` pane multi-selection: `Copy N Paths`, `Refresh`, `Exit Archive`.
  - `.zip` pane `..` row: `Exit Archive` (at root) or `Open Parent Folder` (in subdir), `Refresh`.
  - `.zip` pane background: `Copy Folder Path`, `Refresh`, `Show Hidden Files`, `Sort By`, `Exit Archive`.
- **Read-Only Guards**:
  - Add `PaneState::is_zip(&self) -> bool` and `Location::is_zip(&self) -> bool`.
  - Guard all mutating entry points (`start_rename`, `start_new_folder`, `trigger_transfer`, `delete_selected`, `copy_selection_to_clipboard`, `paste_from_clipboard`, `compress_selected`, `extract_selected`, `toggle_bookmark`, `open_in_terminal`, `reveal_in_finder`, `calculate_pane_sizes`, `start_in_app_drag`, drop target validators) cleanly when `is_zip()`.
- **Quick Look (`src/preview/mod.rs`, `src/app/preview.rs`)**:
  - For `Location::Zip`, build an immediate `MetadataPreview` using the cached `ZipArchiveIndex` metadata (Kind, Size, Packed Size + compression method + encrypted note in `note` or structured fields, Modified, Permissions if present, Location = `<archive.zip>/<inner_path>`), with `thumbnail_eligible = false` and `dir_size = DirSizeDisplay::None`.
- **Devtools Scene (`src/scenes.rs`)**:
  - Add a deterministic `zip-browsing` scene (e.g., left pane inside a virtual `.zip` archive with `[ZIP]` badge and subfolders/files, right pane local destination) for headless `--snap` / `--tree` visual verification.

## Risks / Trade-offs

- **[Risk] Breaking muscle memory for users expecting `Enter` on `.zip` to launch Archive Utility** → **Mitigation**: Keep `Extract` prominently in the `.zip` context menu and `File -> Extract`, and add `Open with Default App` right below `Open` in the local `.zip` context menu so native macOS launching stays one click away.
- **[Risk] Large or adversarial `.zip` files (many entries, deep nesting, zip slip `../` paths, duplicate names, malformed UTF-8)** → **Mitigation**: Enforce strict `16 MiB` Central Directory byte cap and `100,000` entry cap in `src/zip_fs.rs`, normalize and filter `..` / NUL paths during tree construction, use `String::from_utf8_lossy`, and cover every edge case with deterministic unit tests.
- **[Risk] External modification of a `.zip` file while a pane is browsing inside it** → **Mitigation**: Watch the archive's parent directory via FSEvents and validate `(len, mtime)` on every quiet refresh or manual `⌘R`; no-op with zero redraws when unrelated sibling files change, and cleanly re-parse or surface a recoverable error if the archive itself changes or disappears.
- **[Risk] `Location` match exhaustiveness regressions across `src/app/`** → **Mitigation**: Rely on Rust's exhaustive `match` on `Location` (avoiding wildcard `_` arms where local-only assumptions could silently misfire) and add targeted headless tests covering every read-only guard, navigation transition, FSEvents invalidation, and Quick Look metadata path.
