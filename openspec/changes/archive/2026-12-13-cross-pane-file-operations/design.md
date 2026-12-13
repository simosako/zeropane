# Design

## Context

zeropane currently consists of `src/fs.rs` (directory enumeration and metadata formatting), `src/pane.rs` (per-pane listing/selection/scroll state), `src/preview.rs` (bounded Quick Look text/image/metadata loader), `src/app.rs` (dual-pane orchestration, `on_key_capture`, off-thread `rune::task::spawn` directory reads), `src/theme.rs`, `src/ui.rs`, and `src/main.rs`. The workspace enforces `#![forbid(unsafe_code)]`, pins Rune at `rev = "cfb58d28f7ac4e3633835bc3104ff0ae0c290b81"`, and maintains zero idle redraws (`at-rest frames 0`).

See `proposal.md` for motivation and `specs/` for behavioral requirements.

## Goals / Non-Goals

**Goals:**
- Implement safe, macOS-native copy, move, Trash, and clipboard file transfers in a dedicated `src/ops.rs` module with `#![forbid(unsafe_code)]` preserved.
- Interoperate cleanly with macOS Finder's clipboard (`NSPasteboard` file URLs) using Rune's built-in clipboard worker (`Tx::copy_rich` / `Tx::read_clipboard` / `ClipboardContent::with_files`) with zero additional clipboard crates.
- Use macOS's native `NSFileManager::trashItemAtURL:resultingItemURL:error:` via `trash = "5"` (`DeleteMethod::NsFileManager`) so Trash operations never spawn AppleScript subprocesses or trigger TCC Finder Automation errors (`-1743`).
- Keep the UI thread completely non-blocking during filesystem mutations and keep idle CPU/GPU usage at zero when settled.
- Support headless testing of keyboard flows, clipboard paste (`rune::MemoryClipboard`), conflict banners, and visual layout without touching the live user clipboard or host Trash.

**Non-Goals:**
- Multi-file selection UI (`Shift+Arrow`, `⌘+Click`) — deferred to Change 4+. (Multi-file clipboard payloads pasted from Finder are still handled sequentially so Finder interoperability works cleanly.)
- Inline rename, new folder creation, undo history, or FSEvents live directory watching — deferred to Change 4+.
- Permanent `rm -rf` deletion bypass — all deletions go through macOS Trash.
- Byte-level progress bar polling timers — status bar displays a lightweight event-driven in-progress message until the worker completes.

## Decisions

### 1. Native macOS Trash via `trash = "5"` with `DeleteMethod::NsFileManager`
- **Choice**: Depend on `trash = "5"` and configure `TrashContext::default()` with `context.set_delete_method(DeleteMethod::NsFileManager)` (via `trash::macos::{DeleteMethod, TrashContextExtMacos}`).
- **Rationale**: `trash`'s default macOS method (`DeleteMethod::Finder`) shells out to `osascript` / AppleEvents to Finder, which fails with `-1743` unless macOS TCC Automation permission is granted and spawns external processes. `DeleteMethod::NsFileManager` calls Apple's `NSFileManager` API directly in-process, works reliably in unsigned development builds, and keeps `zeropane` strictly `#![forbid(unsafe_code)]`.
- **Alternatives considered**: Writing direct `objc2-foundation` bindings (unnecessary boilerplate and `unsafe` surface) or spawning `osascript` (slow and TCC-fragile).

### 2. Native macOS Clipboard Integration via Rune's `ClipboardContent::with_files`
- **Choice**:
  - `⌘C` calls `tx.copy_rich(ClipboardContent::new(entry.name.clone()).with_files([entry.path.clone()]))`, which writes `NSPasteboardTypeFileURL` plus plain-text filename fallback via Rune's background clipboard worker.
  - `⌘V` (copy) and `⌥⌘V` (move) call `tx.read_clipboard(...)`, which requests `Forms::All` on macOS and delivers `content.files()` asynchronously on a subsequent frame without blocking the event thread.
  - For `⌥⌘V`, macOS keyboards map Option+V to a non-ASCII symbol (`√`) in `logical_key`, so `on_key_capture` matches `ev.mods.cmd && ev.mods.alt && !ev.mods.ctrl && !ev.mods.shift` against either `Key::Command(c)` (`v`/`V`) OR `tx.key_base()` (`Some('v' | 'V')`). This guarantees correct behavior across US, JIS, and international macOS layouts as well as headless `Runtime::key` tests.
- **Rationale**: Zero extra dependencies, automatic Finder interoperability, non-blocking clipboard I/O, and deterministic headless testing via `Runtime::use_clipboard(&MemoryClipboard)`.
- **Alternatives considered**: In-app-only `Option<PathBuf>` clipboard state (cannot copy from Finder into zeropane or vice versa).

### 3. Dedicated `src/ops.rs` Engine with Symlink Preservation and Staged Overwrite
- **Choice**: Isolate all filesystem mutation primitives in `src/ops.rs`:
  - `TransferKind` (`Copy`, `Move`), `ConflictResolution` (`KeepBoth`, `Overwrite`), `TransferItem { src: PathBuf, dst_dir: PathBuf }`, `OpOutcome`.
  - **Pre-flight validation**: Reject missing source, same-directory move (`src.parent() == Some(dst_dir)`), and self/descendant directory transfer (canonicalize existing ancestors / lexical prefix check so copying `/a/dir` into `/a/dir` or `/a/dir/sub` fails safely before writing).
  - **Conflict detection**: Check `fs::symlink_metadata(&target_path).is_ok()` (catches broken symlinks as well as regular files/dirs). For a same-path copy (`src == target_path`), flag `allow_overwrite = false` so the conflict banner only permits Keep Both or Cancel.
  - **Unique sibling naming (`KeepBoth`)**: Preserve file extensions and `.app` bundle suffixes (`main.rs` → `main 2.rs`, `MyApp.app` → `MyApp 2.app`, `.gitignore` → `.gitignore 2`, `folder` → `folder 2`), probing sequentially with `symlink_metadata` until a free path is found.
  - **Recursive copy**: Traverse with `fs::symlink_metadata`; recreate symlinks via `std::os::unix::fs::symlink(fs::read_link(...))` instead of dereferencing (critical for macOS `.app` bundles containing framework symlinks), copy regular files with `fs::copy`, and preserve POSIX permissions (`fs::set_permissions`) on created files and directories.
  - **Move**: Attempt fast atomic `fs::rename(&src, &dst)` first. If `ErrorKind::CrossesDevices` (`EXDEV`, e.g., moving between external drives and internal APFS volume), fall back to recursive copy into `dst` and remove `src` only after the copy completes cleanly.
  - **Safe overwrite**: When `Overwrite` is chosen for a distinct `src != dst`, stage the copy into a temporary sibling in `dst_dir` (`.zeropane-tmp-...`) before replacing the existing target (or directly replace for atomic same-volume file-to-file rename), cleaning up any temporary staging path on error so a mid-copy failure does not destroy the prior destination.
- **Rationale**: Prevents silent data loss, infinite symlink recursion, broken `.app` bundles, and cross-volume move failures while remaining compact and std-only.

### 4. Lightweight Single-Active-Operation Queue & Inline Conflict Banner
- **Choice**: Add two focused fields to `AppState`:
  - `active_op: Option<ActiveOpState>` — tracks a running background task (`label`, optional remaining queued items for multi-file Finder pastes) so overlapping mutation shortcuts are safely refused with a clear status notice instead of racing.
  - `pending_conflict: Option<ConflictPrompt>` — holds the conflicting `TransferKind`, `src`, `dst_dir`, `target_name`, `allow_overwrite`, and any remaining queued items from a multi-file paste.
- **UI**: Render a compact dark inline confirmation banner directly above the bottom status bar (`ui.rs`, `theme.rs`) when `pending_conflict` is `Some(...)`:
  - Displays warning icon/accent, `"<name>" already exists in <abbreviated dst_dir>`, and interactive buttons: `[Return / K] Keep Both`, `[O] Overwrite` (omitted when `!allow_overwrite`), and `[Esc] Cancel`.
  - When `pending_conflict` is open, `on_key_capture` routes `Enter`/`K`, `O`, and `Escape` directly to conflict resolution while ignoring pane navigation/mutation keys and still passing through `⌘Q`, `⌘W`, `⌘M`, `⌘H`.
- **Rationale**: Matches `design/mock.jpg`'s clean dark aesthetic without native modal dialog blocking, works identically in headless Rune `--snap`/`--tree` verification, and keeps keyboard-first speed.

### 5. Affected Pane Refresh, Cursor Preservation, and Quick Look Synchronization
- **Choice**: Extend `PaneState` with `begin_refresh(&mut self, select_name: Option<String>, fallback_index: usize) -> u64` (alongside `begin_navigation`) so post-operation reloads:
  - Keep existing entries visible briefly while the off-thread re-read completes (avoiding jarring "Loading directory…" flicker).
  - Select the newly copied/moved item in the destination pane if desired, or preserve the active pane's cursor proximity (`fallback_index.min(entries.len() - 1)`) after a move or Trash removal instead of resetting to row 0.
  - Refresh both left and right panes whenever their `cwd` matches a modified directory (source parent, destination directory, or if a pane's `cwd` was inside a moved/trashed directory, reload it cleanly so the user sees the error/recovery state rather than stale entries).
  - Trigger `refresh_preview_for_active(tx)` when the active pane finishes reloading while Quick Look is open, ensuring a moved or trashed previewed entry immediately transitions to the next selected entry or empty placeholder.
- **Rationale**: Eliminates stale listings and stale Quick Look previews while preserving scroll/cursor ergonomics and zero idle polling.

## Risks / Trade-offs

- **[TOCTOU race between conflict check and worker execution]** → Re-check destination existence inside the worker thread when `ConflictResolution` is not yet set; if a file appeared concurrently between UI check and worker start, return `OpOutcome::Conflict` back to the UI to show the conflict banner cleanly instead of blindly overwriting.
- **[Large directory copy duration]** → Because execution runs on `rune::task::spawn`, the UI stays responsive (window resize, pane browsing, Quick Look remain interactive). Concurrent mutations are guarded by `active_op` until completion.
- **[External volume Trash limitations on macOS]** → `NSFileManager::trashItemAtURL` may return an error on certain network/read-only/unsupported volumes. Surface the native error message concisely in the status bar without crashing or falling back to permanent unlink.
- **[Status bar width at narrower window sizes]** → Truncate the status summary (`grow(1.0).min_w(0.0).truncate()`) while keeping compact shortcut hints (`[Tab] Pane  [Space] Quick Look  [F5] Copy  [F6] Move  [F8 / ⌘⌫] Trash`) cleanly aligned.
