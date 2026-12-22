# Tasks

## 1. Isolated macOS `clonefile(2)` FFI Boundary

- [x] 1.1 Update `[lints.rust]` in `Cargo.toml` and crate root attribute in `src/main.rs` from `unsafe_code = "forbid"` / `#![forbid(unsafe_code)]` to `unsafe_code = "deny"` / `#![deny(unsafe_code)]`, and declare `mod macos_clone;` in `src/main.rs`; verify `cargo check --all-targets` compiles cleanly with zero warnings outside the dedicated boundary module.
- [x] 1.2 Implement `src/macos_clone.rs` wrapping Darwin's `clonefile(2)` with `CLONE_NOFOLLOW | CLONE_NOOWNERCOPY`, returning `Result<CloneAttempt, io::Error>` (`Cloned`, `Unsupported`, `CrossDevice`) with `#[allow(unsafe_code)]` scoped strictly to the single syscall call and explicit `// SAFETY:` comments, and add unit tests covering APFS CoW cloning (distinct inode, preserved bytes & permissions, Copy-on-Write edit independence), `EEXIST` non-overwrite safety, `CLONE_NOFOLLOW` symlink non-dereferencing, and interior-NUL path rejection; verify with `cargo test macos_clone`.

## 2. Same-Volume APFS Fast-Clone Integration in `src/ops.rs`

- [x] 2.1 Integrate per-file APFS cloning into `copy_entry_recursive` in `src/ops.rs` with a `CopyContext` tracking the destination parent device ID (`dst_dev: Option<u64>`) and a sticky `clone_supported: bool` flag: skip cloning when `src_meta.dev() != dst_dev`, fall back cleanly to `fs::copy` + `fs::set_permissions` on `CloneAttempt::Unsupported` (disabling further clone attempts for the rest of the recursive copy) or `CloneAttempt::CrossDevice` (per-file fallback), preserve symlink and read-only directory handling, and propagate hard errors (`EEXIST`, `ENOENT`, `EACCES`, `ENOSPC`, `EROFS`, `EIO`) without masking them; verify compilation and existing transfer tests with `cargo test ops::`.
- [x] 2.2 Add deterministic unit tests in `src/ops.rs` exercising the clone-and-fallback dispatch (`Cloned` fast path, `Unsupported` sticky fallback across multiple files in a directory copy, `CrossDevice` per-file fallback, hard error propagation without fallback, and end-to-end APFS same-volume `Copy`, `KeepBoth`, `Overwrite`, `.app` bundle, symlink, and read-only directory copy); verify with `cargo test ops::`.

## 3. Documentation & Full Verification

- [x] 3.1 Update `README.md` (and `design/roadmap.md` if appropriate during apply/archive) to document same-volume APFS Copy-on-Write fast-clone copying and accurately describe crate-wide `#![deny(unsafe_code)]` with the isolated macOS `clonefile(2)` FFI boundary; verify documentation matches implemented behavior.
- [x] 3.2 Run full workspace checks (`cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test`) and verify all checks pass with zero warnings and zero regressions.
