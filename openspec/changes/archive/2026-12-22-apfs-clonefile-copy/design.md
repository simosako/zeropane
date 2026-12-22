# Design

## Context

See [proposal.md](proposal.md) for motivation. Currently, all file copy workflows in zeropane route through `copy_entry_recursive` in `src/ops.rs`, which handles symlinks via `read_link` + `symlink`, traverses directories recursively, and copies every regular file via `std::fs::copy` + `fs::set_permissions`. Overwrite transfers in `perform_overwrite_transfer` already copy into a fresh temporary staging path (`.zeropane-stage-*`) in `dst_dir` before atomically swapping it into `target`.

Constraints:
- macOS only; zero cross-platform abstractions.
- Zero new third-party crates; keep compile time, binary size, and memory footprint minimal.
- `Cargo.toml` and `src/main.rs` currently set `unsafe_code = "forbid"`, while `AGENTS.md` permits confining minimal macOS FFI to small, well-tested boundary modules with explicit `// SAFETY:` comments.
- All filesystem operations execute off the UI thread with zero idle polling or timers.

## Goals / Non-Goals

**Goals:**
- Use Darwin's `clonefile(2)` syscall for regular files whenever source and destination reside on the same APFS volume, covering all copy workflows (`F5`, `⌘V`, drag-and-drop copy, `Keep Both`, staged `Overwrite`, and regular files inside copied directories / `.app` bundles).
- Keep the `unsafe` FFI surface minimal, isolated in a dedicated `src/macos_clone.rs` module, with zero added Cargo dependencies.
- Fall back cleanly and efficiently to `std::fs::copy` + `fs::set_permissions` when source and destination are on different volumes or on a non-APFS / clone-unsupported volume.
- Never silently overwrite an existing destination path (`EEXIST`) or mask hard I/O errors.

**Non-Goals:**
- Cloning entire directory hierarchies with a single `clonefile(2)` call (Apple's `clonefile(2)` man page explicitly discourages directory cloning; per-file cloning inside `copy_entry_recursive` preserves read-only directory handling, symlink semantics, nested mountpoints, and future progress/cancellation hooks).
- Adopting `copyfile(3)` recursive copying or changing cross-volume extended-attribute/ACL copy semantics in this change.
- Adding byte-level progress bars, mid-transfer cancellation, or `Move` changes (same-volume moves already use atomic `fs::rename`, which is faster than cloning).

## Decisions

### 1. Per-file `clonefile(2)` inside `copy_entry_recursive` (vs. directory-level `clonefile(2)` or `copyfile(3)`)

- **Chosen**: Invoke `clonefile(2)` per regular file inside `copy_entry_recursive`.
- **Rationale**:
  - Apple's `man 2 clonefile` explicitly states: *"Cloning directories with these functions is strongly discouraged."*
  - Per-file cloning preserves zeropane's existing symlink handling (`read_link` + `symlink`), deferred directory permission application (so read-only directories can still be populated before chmod), and nested mountpoint traversal (if a subdirectory crosses a mount boundary, only files on the other mount fall back).
  - Keeps `copy_entry_recursive` structured cleanly for future per-file progress reporting and cancellation without needing a separate callback architecture.
- **Alternatives considered**:
  - *Directory-level `clonefile(2)`*: Discouraged by Apple; blocks a worker thread atomically for huge trees with no progress/cancellation hook and fails the whole tree on any embedded mountpoint or unsupported entry.
  - *`copyfile(3)` with `COPYFILE_CLONE | COPYFILE_RECURSIVE`*: Larger FFI surface (`copyfile_state_t` lifecycle, callbacks, flag matrix) and replaces `copy_entry_recursive` wholesale; unnecessary complexity when per-file `clonefile(2)` is a single syscall.

### 2. Minimal zero-dependency FFI boundary module (`src/macos_clone.rs`) and lint policy

- **Chosen**:
  - Change crate-level `unsafe_code` lint from `forbid` to `deny` in `Cargo.toml` and `src/main.rs`.
  - Introduce `src/macos_clone.rs` declaring the Darwin `libSystem` symbol directly via `unsafe extern "C"`:
    ```rust
    unsafe extern "C" {
        fn clonefile(src: *const c_char, dst: *const c_char, flags: u32) -> c_int;
    }
    ```
  - Apply `#[allow(unsafe_code)]` solely to the narrow syscall wrapper function in `src/macos_clone.rs`, with explicit `// SAFETY:` comments documenting NUL-terminated `CString` pointer validity for the synchronous duration of the call.
- **Rationale**:
  - Uses only `std::ffi::{CString, c_char, c_int}` and `std::os::unix::ffi::OsStrExt` — zero new Cargo dependencies (`Cargo.lock` unchanged).
  - Keeping `deny(unsafe_code)` at crate level guarantees every other module remains checked by the compiler as 100% safe Rust, matching `AGENTS.md` engineering guidelines.
- **Alternatives considered**:
  - *Adding `libc` or a third-party `clonefile` crate*: Adds a direct dependency in `Cargo.toml` just for one 3-argument Darwin syscall and two constant flags (`CLONE_NOFOLLOW`, `CLONE_NOOWNERCOPY`).

### 3. Safe `clonefile` flags and error classification

- **Chosen**: Call `clonefile(src_c, dst_c, CLONE_NOFOLLOW | CLONE_NOOWNERCOPY)` (`0x0001 | 0x0002`) and return a structured result:
  ```rust
  pub enum CloneAttempt {
      /// File was cloned atomically via APFS Copy-on-Write.
      Cloned,
      /// Destination volume/filesystem does not support cloning (`ENOTSUP` / `EOPNOTSUPP`).
      Unsupported,
      /// Source and destination reside on different devices (`EXDEV`).
      CrossDevice,
  }
  ```
  - Return `Result<CloneAttempt, io::Error>` where:
    - `0` → `Ok(CloneAttempt::Cloned)`
    - `ENOSYS` / `ENOTSUP` / `EOPNOTSUPP` (macOS errno `45` / `78`, matched via raw OS error and `io::ErrorKind::Unsupported`) → `Ok(CloneAttempt::Unsupported)`
    - `EXDEV` (macOS errno `18`, matched via `io::ErrorKind::CrossesDevices`) → `Ok(CloneAttempt::CrossDevice)`
    - All other errors (`EEXIST`, `ENOENT`, `EACCES`, `EPERM`, `EROFS`, `ENOSPC`, `EIO`, `ENAMETOOLONG`, `ENOTDIR`, `ELOOP`, `EDEADLK`, or interior NUL in path) → `Err(io::Error)`.
- **Rationale**:
  - `CLONE_NOFOLLOW` prevents following symlinks even under concurrent replacement races.
  - `CLONE_NOOWNERCOPY` ensures consistent destination ownership matching standard file creation even if invoked with elevated privileges.
  - Distinguishing `Unsupported` and `CrossDevice` from hard errors guarantees `EEXIST`, `ENOSPC`, `EACCES`, and `EIO` are never silently swallowed or turned into destructive overwrites.

### 4. Same-volume pre-check and sticky fallback during recursive traversal

- **Chosen**: Introduce a small `CopyContext` (or parameters `dst_dev: Option<u64>` and `clone_supported: bool`) passed through `copy_entry_recursive_inner`:
  - At the root of `copy_entry_recursive(src, dst)`, resolve `dst`'s parent directory `dev()` once via `fs::metadata(dst_parent).ok().map(|m| m.dev())`.
  - Before calling `try_clone_file` on a regular file, check `clone_supported && dst_dev.is_some_and(|d| d == src_meta.dev())`.
  - If `src_meta.dev() != dst_dev`, skip `clonefile` immediately and run `fs::copy` + `fs::set_permissions` (zero wasted syscalls on cross-volume directory copies).
  - If `try_clone_file` returns `CloneAttempt::Unsupported`, set `clone_supported = false` for the rest of that copy operation and fall back to `fs::copy` + `fs::set_permissions`.
  - If `try_clone_file` returns `CloneAttempt::CrossDevice`, fall back to `fs::copy` + `fs::set_permissions` for that file without permanently disabling `clone_supported` (in case a single nested mountpoint crossed devices inside an APFS tree).
  - When `CloneAttempt::Cloned` succeeds, no extra `fs::set_permissions` call is needed because `clonefile(2)` preserves POSIX mode bits (with `setuid`/`setgid` safely stripped by the kernel).
- **Rationale**:
  - Avoids O(N) failing syscalls on cross-volume copies and non-APFS volumes (exFAT, HFS+, SMB) while keeping same-volume APFS copies at 1 syscall per regular file.
  - Requires zero extra `stat` calls per file since `src_meta` is already fetched via `fs::symlink_metadata(src)` in `copy_entry_recursive`.

### 5. Verification strategy

- Unit tests in `src/macos_clone.rs`:
  - Verify `try_clone_file` succeeds on an APFS temp directory (or returns `Unsupported` cleanly on a non-APFS test runner without panicking), preserves file bytes and permissions, creates an independent CoW file (mutating source after clone does not mutate destination, and vice versa), and returns `AlreadyExists` (`EEXIST`) without modifying an existing destination file.
  - Verify on APFS that a cloned file has a distinct inode (`ino()`) from the source while preserving permissions/content, and verify `CLONE_NOFOLLOW` does not dereference a symlink if passed directly.
  - Verify interior NUL path rejection cleanly returns `InvalidInput`.
- Unit tests in `src/ops.rs`:
  - Exercise `copy_file_with_cloner` (injectable helper or direct `execute_transfer` tests) to deterministically test all fallback branches: `Cloned` path, `Unsupported` sticky fallback (verifying subsequent files in a directory copy do not invoke the cloner again), `CrossDevice` per-file fallback, and hard error propagation (`EEXIST` / `PermissionDenied`) without falling back.
  - Existing end-to-end `execute_transfer` tests (`Copy`, `KeepBoth`, `Overwrite`, recursive directories, `.app` bundles, symlinks, read-only directories) validate full integration.

## Risks / Trade-offs

- **[Risk] Delayed `ENOSPC` / shared-block space accounting on CoW clones** → Inherent APFS behavior shared with macOS Finder; documented clearly so users understand clones share blocks until modified.
- **[Risk] Metadata fidelity difference between APFS clone (`clonefile` preserves xattrs/timestamps) and cross-volume fallback (`fs::copy` copies data + POSIX mode)** → Acceptable for this focused change (preserves existing fallback behavior and matches current spec); full xattr/timestamp preservation on cross-volume fallback can be added independently later if desired.
- **[Risk] Relaxing `unsafe_code` from `forbid` to `deny` at crate root** → Mitigated by keeping `deny(unsafe_code)` in both `Cargo.toml` and `src/main.rs` and restricting `#[allow(unsafe_code)]` to a single ~20-line wrapper function in `src/macos_clone.rs` with explicit `// SAFETY:` comments and unit tests; `README.md` wording will be updated accurately to reflect this isolated FFI boundary.
- **[Risk] CI runner filesystem variation** → GitHub Actions macOS runners use APFS, so clone tests exercise the real APFS fast path; tests that check fallback behavior use deterministic injection so all branches are covered regardless of runner mount layout.
