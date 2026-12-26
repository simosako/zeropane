# Design

## Context

See `proposal.md` for motivation and scope.

zeropane already provides:
- Off-thread file operation orchestration (`ActiveOp`, `OpOutcome`, `TransferControl`, `LiveOpProgress`, delayed `200 ms` progress reveal via `tx.wake_after`, and `Escape` / status-bar `Cancel (Esc)` cancellation) in `src/ops.rs`, `src/app/operations.rs`, and `src/ui/mod.rs`.
- macOS APFS `clonefile(2)` copying (`src/macos_clone.rs`), `unique_sibling_path`, `split_name_for_duplicate`, `unique_temp_path`, and read-only-safe `remove_partial_entry` in `src/ops.rs`.
- Read-only pure-Rust ZIP/ZIP64 Central Directory parsing in `src/preview/zip.rs`.
- Native macOS menu bar construction (`src/menu.rs`) and row context menus (`src/app/input.rs`).

## Goals / Non-Goals

**Goals:**
- Deliver Finder-compatible `.zip` compression and extraction in the active pane with zero new third-party dependencies.
- Keep all compression, staging, extraction, and cleanup strictly off the UI thread with prompt cooperative cancellation (~30 ms child termination polling only while an archive process is active; zero idle polling when settled).
- Guarantee zero partial output on cancellation or failure via hidden same-directory staging and atomic final rename.
- Maintain `#![deny(unsafe_code)]` across all new code.

**Non-Goals:**
- Extracting to the opposite pane or multi-`.zip` batch extraction.
- Interactive password prompts for encrypted `.zip` archives.
- Virtual read-only `.zip` folder browsing or single-entry selective extraction (deferred to a dedicated follow-up OpenSpec change).
- Adding global keyboard shortcuts or changing `Enter` / double-click `tx.open_path` behavior on `.zip` files.

## Decisions

### 1. Isolated `src/archive.rs` module wrapping `/usr/bin/ditto`
**Decision**: Create a focused `src/archive.rs` module for archive naming, validation, multi-item APFS-clone staging, `/usr/bin/ditto` child supervision, smart extraction unwrapping, and cleanup, while re-exporting/integrating outcomes through `src/ops.rs` (`OpOutcome`).
**Rationale**: Keeps `src/ops.rs` from growing further (continuing the modular structure established after the recent codebase split) and isolates subprocess execution cleanly for unit testing.
**Alternatives considered**:
- *Adding a Rust `zip` + `flate2` crate*: Adds significant dependency weight, build time, and loses macOS `--sequesterRsrc` / resource fork / `.app` bundle metadata fidelity compared to Finder's own `ditto` engine.
- *Calling `/usr/bin/zip` & `/usr/bin/unzip`*: Poor macOS extended attribute / resource fork / `.app` bundle handling and inconsistent UTF-8 / `__MACOSX` behavior compared to `ditto`.

### 2. Compression strategy for single vs. multi-item selections
**Decision**:
- **Single entry** (`srcs.len() == 1`):
  - Output base name uses `ops::split_name_for_duplicate(name, is_dir)`: `<stem>.zip` for regular files and `.app` bundles (preserving full name for extensionless dotfiles like `.env` -> `.env.zip`), and `<name>.zip` for regular directories.
  - Stage directly into a hidden temp file in `dst_dir` (`.zeropane-zip-<pid>-<nanos>-<seq>.zip`) via `/usr/bin/ditto -c -k --sequesterRsrc --keepParent <src> <stage_zip>`.
  - On success, move `<stage_zip>` to the first unused candidate (`<base>.zip`, then `unique_sibling_path`) via `fs::rename` (re-checking collision right before rename so concurrent external files are never overwritten; if another process won the race, pick the next unique sibling name).
- **Multiple entries** (`srcs.len() >= 2`):
  - Because `ditto -c -k` accepts a single source directory, create a hidden staging directory `.zeropane-zip-stage-<pid>-<nanos>-<seq>` inside `dst_dir` and populate each selected item into it using `ops::copy_entry_for_staging` (which reuses `copy_entry_recursive_with` + APFS `clonefile(2)` + `TransferControl`). On APFS volumes this clones regular files with Copy-on-Write (near-instant, zero data duplication), preserves symlinks without dereferencing, and transparently falls back to chunked copy on non-APFS volumes while remaining cancellable throughout.
  - Run `/usr/bin/ditto -c -k --sequesterRsrc <stage_dir> <stage_zip>` (omitting `--keepParent` so all selected entries sit directly at the archive root, matching Finder's "Compress N Items").
  - Remove `<stage_dir>` unconditionally via `ops::remove_partial_entry` (whether succeeded, failed, or cancelled) and rename `<stage_zip>` to `Archive.zip` (or `Archive 2.zip`, ...).
- **Special single-symlink edge case**: Because `ditto` follows top-level symlink arguments passed directly on the CLI, stage a single top-level symlink inside a temporary staging directory (or let `copy_entry_for_staging` recreate the symlink inside `<stage_dir>`) when `symlink_metadata(src).file_type().is_symlink()` is true, avoiding unintended symlink target dereferencing or dangling-symlink failures.

**Alternatives considered**:
- *Staging via hardlinks*: Fails on directories and macOS `.app` bundles; APFS `clonefile(2)` + recursive directory copy handles files, directories, `.app` bundles, and symlinks uniformly.
- *Passing multiple sources to `ditto -c`*: Not supported by macOS `ditto` (`ditto -c` takes a single `src` argument).

### 3. Extraction strategy: hidden staging + Archive Utility smart unwrapping + encryption pre-check
**Decision**:
- **Pre-flight encrypted check**: Before spawning `ditto`, perform a fast bounded check of the `.zip` Central Directory (reusing `preview::zip::is_zip_encrypted` or inspecting encryption flags with small bounds). If the archive is marked encrypted, fail immediately with `"Cannot extract \"<name>\": password-protected .zip archives are not supported"` without spawning a subprocess.
- **Hidden staging**: Create `.zeropane-extract-stage-<pid>-<nanos>-<seq>` inside `parent_dir` (same filesystem as the final destination so the final move is an atomic `fs::rename`, never a cross-volume copy).
- **Subprocess invocation**: Spawn `/usr/bin/ditto -x -k <src_zip> <stage_dir>` with `stdin(Stdio::null())`, `stdout(Stdio::null())`, and `stderr(Stdio::piped())` (drained in bounded fashion or via a tiny reader thread capped at 16 KiB so stderr can never fill the pipe buffer and deadlock).
- **Smart unwrapping** on exit code 0:
  - List top-level entries in `<stage_dir>`, removing any residual `__MACOSX` entry if present.
  - **0 entries**: Remove `<stage_dir>` and return `OpOutcome::NoOp(format!("\"{zip_name}\" is empty"))`.
  - **1 entry**: Compute the non-colliding final path in `parent_dir` (`parent_dir.join(&entry_name)` or `unique_sibling_path`), atomically `fs::rename` that single entry out of `<stage_dir>`, and remove `<stage_dir>`.
  - **2+ entries**: Compute wrapper folder stem by stripping `.zip` case-insensitively (falling back to `<zip_name> extracted` if stem is empty), compute non-colliding folder path via `unique_sibling_path`, and atomically `fs::rename(<stage_dir>, dst_dir)`.
- **Cleanup guard**: Any cancellation or error calls `ops::remove_partial_entry(&stage_dir)` (making nested read-only directories writable first) so zero partial files remain.

### 4. Cooperative cancellation of `/usr/bin/ditto`
**Decision**:
- Reuse `TransferControl` (`Arc<AtomicBool>`) stored in `ActiveOp`.
- While waiting for the `ditto` child process on the background worker thread, loop on `child.try_wait()`:
  - If `control.is_cancelled()` becomes `true`, immediately call `let _ = child.kill(); let _ = child.wait();`, clean up staging files/dirs, and return `OpOutcome::Cancelled`.
  - Otherwise sleep `30 ms` on the worker thread (strictly bounded to the lifetime of the running subprocess; zero timers or polling once `ditto` exits).
- Also check `control.is_cancelled()` before spawning, during multi-item staging, and before final atomic publish so late cancels never leak partial outputs.

**Alternatives considered**:
- *Storing `Child` PID inside `TransferControl` to send `SIGTERM`/`SIGKILL` directly from the UI thread*: Requires `libc::kill` (`unsafe` FFI) and risks PID-reuse races if the child already exited. Polling `child.try_wait()` every `30 ms` on the worker thread is 100% safe Rust (`#![deny(unsafe_code)]`), immune to PID reuse, and stops `ditto` within 30 ms.

### 5. Reusing `ActiveOp`, `LiveOpProgress`, and live `/usr/bin/ditto -V` progress reporting
**Decision**:
- Generalize `LiveOpProgress`'s operation label from `TransferKind` (`Copy` / `Move`) to an `OpProgressKind` enum (`Copy`, `Move`, `Compress`, `Extract`) sharing the same determinate percentage + proportional bar and indeterminate live bytes/files formatting:
  - Determinate: `Compressing "rune" — 42% (148.0 MB / 352.0 MB)`, `Compressing 3 items — 65% (12.4 MB / 19.0 MB)`, `Extracting "release.zip" — 78% (274.5 MB / 352.0 MB)`.
  - Indeterminate fallback (when a huge directory exceeds pre-scan bounds): `Compressing "rune" — 148.0 MB (4312 files)`.
- Pass `-V` to `/usr/bin/ditto` and stream `child.stderr` line-by-line on a dedicated reader thread (reusing a single byte buffer with zero per-line allocation):
  - Parse `<N> bytes for <path>` and `linked <path>` lines into lock-free `AtomicU64` (`bytes_done`, `files_done`) counters, skipping `__MACOSX/` entries for `files_done` and ignoring verbose progress noise (`>>> Copying`, `copying file`, `copying symlink`, `creating`) while capturing only genuine error lines (capped at 16 KiB) for failure reporting.
  - Obtain `bytes_total` deterministically without stalling the UI thread:
    - **Compress**: reuse the bounded, cancellable `ops::prescan_entries_total_bytes` (`50,000` entries / `400 ms` cap).
    - **Extract**: read `total_uncompressed` directly from the fast ZIP Central Directory pre-check (`preview::inspect_zip_precheck`).
- Publish throttled progress snapshots (`PROGRESS_EMIT_INTERVAL = 100 ms`) via `handle.update_if(|s, _| s.apply_op_progress(op_id, snap))` after `PROGRESS_SHOW_DELAY = 200 ms`, keeping fast archive ops flicker-free and settled windows at zero idle redraws.
- Add `OpOutcome::Archived { output_path, item_count }` and `OpOutcome::Extracted { output_path, archive_name }` so `finish_op_outcome` clears `redo_stack`, clears source multi-selection (for compress), refreshes panes showing the target directory with `output_path` selected and scrolled into view, and sets concise confirmation notices (`Compressed "src" to "src.zip"`, `Compressed 3 items to "Archive.zip"`, `Extracted "release.zip" to "release"`).

### 6. Menu & Context Menu placement
**Decision**:
- **Row context menu (`src/app/input.rs`)**:
  - Single real entry: if `is_zip_archive_entry(entry)` (regular file whose name ends with `.zip` case-insensitively), show `Extract` (`enabled(can_mutate)`). Otherwise show `Compress "<name>"` (`enabled(can_mutate)`). Place right after `Move to Opposite Pane` (before `Copy` / `Copy Path`).
  - Multi-selection (`count >= 2`): show `Compress {count} Items` (`enabled(can_mutate)`) right after `Move {count} Items to Opposite Pane`.
- **macOS `File` menu (`src/menu.rs`)**:
  - Add a separator after `Reveal in Finder`, followed by `Compress` (`id = "file-compress"`) and `Extract` (`id = "file-extract"`), with no key equivalents (matching Finder and avoiding shortcut conflicts).

## Risks / Trade-offs

- **[Risk] Non-APFS multi-item compression staging duplicates source bytes temporarily** → Mitigation: On APFS (the default macOS filesystem), `clonefile(2)` uses Copy-on-Write with zero extra block allocation; on non-APFS volumes, staging stays cancellable at every chunk and deletes the staging directory immediately on finish, error, or cancel.
- **[Risk] Concurrent external file creation racing between `unique_sibling_path` check and `fs::rename`** → Mitigation: Re-check destination existence right before publishing; on macOS, `rename(2)` would overwrite an existing file if one appeared, so check `symlink_metadata(&candidate)` in a retry loop with `unique_sibling_path` (or `link`+`unlink` for files where feasible) right before committing the staged artifact.
- **[Risk] `ditto` writing large stderr output filling the OS pipe buffer** → Mitigation: Drain `child.stderr` on a scoped helper or bounded reader (capped at 16 KiB) while supervising `try_wait()` so the child can never block on pipe writes.
- **[Risk] `.zip` file name collision with case-insensitive APFS (e.g., `Foo.zip` vs `foo.zip`)** → Mitigation: `fs::symlink_metadata(&candidate)` queries APFS directly, so case-insensitive collisions are detected accurately and automatically disambiguated (`Foo 2.zip`).
