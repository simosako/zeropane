//! Isolated macOS FFI boundary for Darwin's APFS Copy-on-Write `clonefile(2)` and exclusive
//! atomic `renamex_np(2)` (`RENAME_EXCL`) syscalls.
//!
//! All other modules in zeropane remain strictly safe Rust under crate-wide `#![deny(unsafe_code)]`.

use std::ffi::{CString, c_char, c_int};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

/// Do not follow symbolic links when resolving `src` (`<sys/clonefile.h>`).
const CLONE_NOFOLLOW: u32 = 0x0001;
/// Do not copy ownership metadata from `src`, matching standard file creation (`<sys/clonefile.h>`).
const CLONE_NOOWNERCOPY: u32 = 0x0002;
/// Flags passed to `clonefile(2)` for safe regular-file cloning.
const CLONE_FLAGS: u32 = CLONE_NOFOLLOW | CLONE_NOOWNERCOPY;

/// Fail with `EEXIST` if the destination path already exists (`<sys/stdio.h>`).
const RENAME_EXCL: u32 = 0x0000_0004;

// macOS Darwin errno values from `<sys/errno.h>`.
const EXDEV: i32 = 18;
const ENOTSUP: i32 = 45;
const ENOSYS: i32 = 78;
const EOPNOTSUPP: i32 = 102;

#[expect(
    unsafe_code,
    reason = "Declare macOS Darwin clonefile(2) and renamex_np(2) syscalls from libSystem"
)]
// SAFETY: `clonefile` and `renamex_np` are exported by macOS `libSystem` since macOS 10.12
// (zeropane targets macOS 13+) with exact C signatures from `<sys/clonefile.h>` and `<sys/stdio.h>`.
unsafe extern "C" {
    fn clonefile(src: *const c_char, dst: *const c_char, flags: u32) -> c_int;
    fn renamex_np(src: *const c_char, dst: *const c_char, flags: u32) -> c_int;
}

/// Non-fatal outcome of attempting an APFS Copy-on-Write file clone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloneAttempt {
    /// Destination file was created atomically as an APFS Copy-on-Write clone.
    Cloned,
    /// Underlying filesystem does not support `clonefile(2)` (`ENOTSUP` / `EOPNOTSUPP` / `ENOSYS`).
    Unsupported,
    /// Source and destination reside on different devices (`EXDEV`).
    CrossDevice,
}

/// Non-fatal outcome of attempting an atomic non-overwriting `renamex_np(RENAME_EXCL)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenameExclAttempt {
    /// Entry was renamed atomically without overwriting any existing destination.
    Renamed,
    /// Underlying filesystem does not support `RENAME_EXCL` (`ENOTSUP` / `EOPNOTSUPP` / `ENOSYS`).
    Unsupported,
}

/// Attempts to create `dst` as a Copy-on-Write APFS clone of `src` using Darwin's `clonefile(2)`.
///
/// - Returns `Ok(CloneAttempt::Cloned)` on success.
/// - Returns `Ok(CloneAttempt::Unsupported)` when the underlying filesystem does not support
///   cloning, allowing callers to fall back to standard file copying.
/// - Returns `Ok(CloneAttempt::CrossDevice)` when `src` and `dst` are on different volumes.
/// - Returns `Err(io::Error)` for hard errors (such as `AlreadyExists`, `NotFound`,
///   `PermissionDenied`, `ReadOnlyFilesystem`, `StorageFull`, or paths containing interior NULs)
///   so callers never silently overwrite an existing destination or mask real I/O failures.
pub fn try_clone_file(src: &Path, dst: &Path) -> io::Result<CloneAttempt> {
    let src_c = path_to_cstring(src)?;
    let dst_c = path_to_cstring(dst)?;

    #[expect(
        unsafe_code,
        reason = "Invoke macOS Darwin clonefile(2) with validated CString paths"
    )]
    // SAFETY: `src_c` and `dst_c` are valid, NUL-terminated `CString` values kept alive for the
    // entire synchronous `clonefile(2)` syscall, and `CLONE_FLAGS` uses documented `<sys/clonefile.h>`
    // bitflags (`CLONE_NOFOLLOW | CLONE_NOOWNERCOPY`).
    let rc = unsafe { clonefile(src_c.as_ptr(), dst_c.as_ptr(), CLONE_FLAGS) };

    if rc == 0 {
        return Ok(CloneAttempt::Cloned);
    }

    classify_clone_error(io::Error::last_os_error())
}

/// Attempts an atomic non-overwriting rename using Darwin's `renamex_np(src, dst, RENAME_EXCL)`.
///
/// - Returns `Ok(RenameExclAttempt::Renamed)` on success.
/// - Returns `Ok(RenameExclAttempt::Unsupported)` when the underlying filesystem does not support
///   `RENAME_EXCL` (e.g., exFAT), allowing callers to fall back after an existence check.
/// - Returns `Err(io::Error)` for `AlreadyExists` (destination concurrently exists),
///   `CrossesDevices` (`EXDEV`), or any other OS failure.
pub fn try_rename_excl(src: &Path, dst: &Path) -> io::Result<RenameExclAttempt> {
    let src_c = path_to_cstring(src)?;
    let dst_c = path_to_cstring(dst)?;

    #[expect(
        unsafe_code,
        reason = "Invoke macOS Darwin renamex_np(2) with validated CString paths"
    )]
    // SAFETY: `src_c` and `dst_c` are valid, NUL-terminated `CString` values kept alive for the
    // entire synchronous `renamex_np(2)` syscall, and `RENAME_EXCL` is documented in `<sys/stdio.h>`.
    let rc = unsafe { renamex_np(src_c.as_ptr(), dst_c.as_ptr(), RENAME_EXCL) };

    if rc == 0 {
        return Ok(RenameExclAttempt::Renamed);
    }

    let err = io::Error::last_os_error();
    if err.kind() == io::ErrorKind::Unsupported
        || matches!(err.raw_os_error(), Some(ENOTSUP | EOPNOTSUPP | ENOSYS))
    {
        return Ok(RenameExclAttempt::Unsupported);
    }
    Err(err)
}

fn path_to_cstring(path: &Path) -> io::Result<CString> {
    CString::new(path.as_os_str().as_bytes()).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "path contains an interior NUL byte",
        )
    })
}

fn classify_clone_error(err: io::Error) -> io::Result<CloneAttempt> {
    if err.kind() == io::ErrorKind::CrossesDevices || err.raw_os_error() == Some(EXDEV) {
        return Ok(CloneAttempt::CrossDevice);
    }
    if err.kind() == io::ErrorKind::Unsupported
        || matches!(err.raw_os_error(), Some(ENOTSUP | EOPNOTSUPP | ENOSYS))
    {
        return Ok(CloneAttempt::Unsupported);
    }
    Err(err)
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;
    use std::fs;
    use std::io;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::path::Path;

    use super::{
        CloneAttempt, ENOSYS, ENOTSUP, EOPNOTSUPP, EXDEV, RenameExclAttempt, classify_clone_error,
        try_clone_file, try_rename_excl,
    };
    use crate::test_support::TestDir;

    #[test]
    fn try_clone_file_clones_regular_file_independently_on_apfs() {
        let root = TestDir::new("clone-cow");
        let src = root.join("source.bin");
        let dst = root.join("cloned.bin");

        let payload = b"zeropane APFS clonefile payload";
        fs::write(&src, payload).expect("write source");
        fs::set_permissions(&src, fs::Permissions::from_mode(0o640)).expect("chmod source");

        let attempt = try_clone_file(&src, &dst).expect("clonefile should not fail");
        match attempt {
            CloneAttempt::Cloned => {
                assert_eq!(fs::read(&dst).expect("read clone"), payload);
                let src_meta = fs::symlink_metadata(&src).expect("stat source");
                let dst_meta = fs::symlink_metadata(&dst).expect("stat clone");
                assert_ne!(
                    src_meta.ino(),
                    dst_meta.ino(),
                    "APFS clone must have a distinct inode"
                );
                assert_eq!(dst_meta.permissions().mode() & 0o777, 0o640);

                // Copy-on-Write independence: mutating source does not alter clone and vice versa.
                fs::write(&src, b"mutated source").expect("mutate source");
                assert_eq!(fs::read(&dst).expect("clone unchanged"), payload);
                fs::write(&dst, b"mutated clone").expect("mutate clone");
                assert_eq!(fs::read(&src).expect("source unchanged"), b"mutated source");
            }
            CloneAttempt::Unsupported => {
                // Non-APFS runner fallback: ensure destination was not partially created.
                assert!(fs::symlink_metadata(&dst).is_err());
            }
            CloneAttempt::CrossDevice => {
                panic!("source and destination in same temp_dir should not report CrossDevice");
            }
        }
    }

    #[test]
    fn try_clone_file_refuses_to_overwrite_existing_destination() {
        let root = TestDir::new("clone-eexist");
        let src = root.join("source.txt");
        let dst = root.join("existing.txt");

        fs::write(&src, b"incoming").expect("write source");
        fs::write(&dst, b"keep me").expect("write existing dst");

        let result = try_clone_file(&src, &dst);
        match result {
            Err(err) => assert_eq!(err.kind(), io::ErrorKind::AlreadyExists),
            Ok(CloneAttempt::Unsupported) => {}
            Ok(other) => panic!("expected AlreadyExists or Unsupported, got {other:?}"),
        }
        assert_eq!(fs::read(&dst).expect("read existing"), b"keep me");
    }

    #[test]
    fn try_clone_file_does_not_dereference_symlink_sources() {
        let root = TestDir::new("clone-nofollow");
        let target = root.join("target.txt");
        let link = root.join("link.txt");
        let dst = root.join("cloned-link.txt");

        fs::write(&target, b"real target").expect("write target");
        std::os::unix::fs::symlink(&target, &link).expect("create symlink");

        match try_clone_file(&link, &dst).expect("clone symlink") {
            CloneAttempt::Cloned => {
                let dst_meta = fs::symlink_metadata(&dst).expect("lstat dst");
                assert!(dst_meta.file_type().is_symlink());
                assert_eq!(fs::read_link(&dst).expect("readlink dst"), target);
            }
            CloneAttempt::Unsupported => {
                assert!(fs::symlink_metadata(&dst).is_err());
            }
            CloneAttempt::CrossDevice => {
                panic!("same temp_dir should not report CrossDevice");
            }
        }
    }

    #[test]
    fn try_clone_file_rejects_paths_with_interior_nul() {
        let bad = Path::new(OsStr::from_bytes(b"/tmp/zeropane\0bad"));
        let good = Path::new("/tmp/zeropane-good");

        let err = try_clone_file(bad, good).expect_err("interior NUL in src must fail");
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);

        let err = try_clone_file(good, bad).expect_err("interior NUL in dst must fail");
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn classify_clone_error_maps_fallback_and_hard_errors() {
        assert_eq!(
            classify_clone_error(io::Error::from_raw_os_error(EXDEV)).expect("EXDEV"),
            CloneAttempt::CrossDevice
        );
        assert_eq!(
            classify_clone_error(io::Error::from_raw_os_error(ENOTSUP)).expect("ENOTSUP"),
            CloneAttempt::Unsupported
        );
        assert_eq!(
            classify_clone_error(io::Error::from_raw_os_error(EOPNOTSUPP)).expect("EOPNOTSUPP"),
            CloneAttempt::Unsupported
        );
        assert_eq!(
            classify_clone_error(io::Error::from_raw_os_error(ENOSYS)).expect("ENOSYS"),
            CloneAttempt::Unsupported
        );

        let hard = classify_clone_error(io::Error::new(io::ErrorKind::AlreadyExists, "exists"))
            .expect_err("AlreadyExists must remain hard error");
        assert_eq!(hard.kind(), io::ErrorKind::AlreadyExists);

        let perm = classify_clone_error(io::Error::new(io::ErrorKind::PermissionDenied, "denied"))
            .expect_err("PermissionDenied must remain hard error");
        assert_eq!(perm.kind(), io::ErrorKind::PermissionDenied);
    }

    #[test]
    fn try_rename_excl_renames_when_free_and_refuses_overwrite() {
        let root = TestDir::new("rename-excl");
        let src = root.join("src.txt");
        let existing = root.join("existing.txt");
        let free = root.join("free.txt");

        fs::write(&src, b"incoming").expect("write src");
        fs::write(&existing, b"keep").expect("write existing");

        match try_rename_excl(&src, &existing) {
            Err(err) => assert_eq!(err.kind(), io::ErrorKind::AlreadyExists),
            Ok(RenameExclAttempt::Unsupported) => {}
            Ok(RenameExclAttempt::Renamed) => {
                panic!("RENAME_EXCL must never overwrite an existing file");
            }
        }
        assert_eq!(fs::read(&existing).expect("existing preserved"), b"keep");
        assert!(src.exists());

        match try_rename_excl(&src, &free).expect("rename to free dst") {
            RenameExclAttempt::Renamed => {
                assert!(!src.exists());
                assert_eq!(fs::read(&free).expect("read renamed"), b"incoming");
            }
            RenameExclAttempt::Unsupported => {
                assert!(src.exists());
            }
        }
    }
}
