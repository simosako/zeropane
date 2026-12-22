# Proposal

## Why

Copying large files, directories, or `.app` bundles on the same macOS APFS volume in zeropane currently performs full byte-by-byte reads and writes via `std::fs::copy`, making copies slow, consuming duplicate disk space, and increasing SSD write wear compared to macOS Finder. Using macOS APFS Copy-on-Write cloning (`clonefile(2)`) for regular files when source and destination reside on the same APFS volume makes same-volume copies nearly instantaneous with near-zero extra storage cost while falling back transparently to standard copying across volumes or on non-APFS filesystems.

## What Changes

- Accelerate regular-file copying inside zeropane's shared recursive copy pipeline (`F5` copy, `⌘C`/`⌘V` paste-copy, in-app `⌥+Drag` copy, external Finder drop-in copy, and `Keep Both` / staged `Overwrite` conflict resolution) by using macOS `clonefile(2)` when source and destination reside on the same APFS volume.
- Perform APFS cloning **per regular file** inside recursive directory and `.app` bundle copies (following Apple's `clonefile(2)` guidance against cloning directory hierarchies directly), preserving symlink non-dereferencing, read-only directory copying, nested mountpoint safety, and future compatibility with per-file progress and cancellation.
- Detect same-volume eligibility via device ID (`dev()`) comparison and fall back transparently to standard copying when source and destination are on different volumes (`EXDEV`) or on non-APFS / clone-unsupported filesystems (`ENOTSUP` / `EOPNOTSUPP`), remembering non-support for the remainder of a recursive copy to avoid redundant failed syscalls.
- Confine the minimal macOS `clonefile(2)` FFI call (`CLONE_NOFOLLOW | CLONE_NOOWNERCOPY`) to a dedicated, well-tested boundary module (`src/macos_clone.rs`) with explicit `// SAFETY:` documentation and zero new crate dependencies, updating the crate-wide lint from `unsafe_code = "forbid"` to `unsafe_code = "deny"` so all other modules remain strictly safe Rust.
- Preserve existing safety invariants: never silently overwrite an existing destination (`EEXIST` propagates as an error), keep `Overwrite` conflict resolution backed by temporary-file staging and atomic swap, keep zero idle CPU/GPU overhead, and update `README.md` / `design/roadmap.md` to reflect APFS fast-clone support accurately.

## Capabilities

### New Capabilities

<!-- None: APFS fast-clone file copying extends the existing `file-operations` capability. -->

### Modified Capabilities

- `file-operations`: Add requirement for macOS APFS Copy-on-Write fast cloning (`clonefile`) on same-volume regular file copies (including files inside copied directories, `.app` bundles, and staged conflict overwrites) with transparent fallback to standard copying when cross-volume or unsupported by the filesystem.

## Impact

- **Code**:
  - `src/macos_clone.rs` (new small FFI boundary module wrapping Darwin `clonefile(2)` with `CLONE_NOFOLLOW | CLONE_NOOWNERCOPY` and unit tests).
  - `src/ops.rs` (integrate per-file APFS clone attempt with same-volume detection, sticky fallback flag per recursive copy, and fallback to `fs::copy` + permission preservation).
  - `Cargo.toml` & `src/main.rs` (change `unsafe_code` lint from `forbid` to `deny`, declare `mod macos_clone;`, keep `#[allow(unsafe_code)]` strictly confined to the single FFI wrapper in `src/macos_clone.rs`).
  - `README.md` & `design/roadmap.md` (document APFS Copy-on-Write fast-clone copy behavior and accurate `unsafe_code` boundary wording).
- **Dependencies**: None (`Cargo.toml` adds zero crates; links directly against macOS `libSystem` via `std::ffi`).
- **Performance & Resource Footprint**: Near-instant O(1) Copy-on-Write regular-file copies on same-volume APFS with near-zero extra disk allocation, zero extra idle memory/CPU/GPU usage, and zero UI-thread blocking.
