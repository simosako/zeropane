//! Shared macOS `.app` bundle validation, directory lookup, and `/usr/bin/open` launch helpers
//! used by [`crate::editor`], [`crate::terminal`], and [`crate::finder`].

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::fs as zfs;

/// Returns `true` when `path` syntactically names a macOS `.app` bundle with a non-empty stem.
#[must_use]
pub(crate) fn is_app_bundle_path(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(zfs::is_app_bundle_name)
}

/// Returns `true` when `path` is an existing macOS `.app` bundle directory on disk.
#[must_use]
pub(crate) fn is_existing_app_bundle(path: &Path) -> bool {
    is_app_bundle_path(path) && path.is_dir()
}

/// Returns the user-facing stem of a custom `.app` bundle path, or `fallback` if unavailable.
#[must_use]
pub(crate) fn custom_app_display_name<'a>(path: &'a Path, fallback: &'a str) -> &'a str {
    path.file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback)
}

/// Validates and serializes a custom `.app` bundle path for `state.conf` persistence.
///
/// Requires an absolute `.app` bundle path so serialized config tokens always round-trip cleanly.
#[must_use]
pub(crate) fn custom_app_config_value(path: &Path) -> Option<String> {
    path.to_str()
        .filter(|s| !s.is_empty() && path.is_absolute() && is_app_bundle_path(path))
        .map(ToOwned::to_owned)
}

/// Returns the first existing `<dir>/<bundle_name>` directory inside `dirs`.
#[must_use]
pub(crate) fn find_bundle_in_dirs(bundle_name: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    for dir in dirs {
        let candidate = dir.join(bundle_name);
        if candidate.is_dir() {
            return Some(candidate);
        }
    }
    None
}

/// Returns `true` when `a` and `b` refer to the same path either lexically or canonically.
#[must_use]
pub(crate) fn paths_match_canonical(a: &Path, b: &Path, a_canon: Option<&Path>) -> bool {
    if a == b {
        return true;
    }
    if let (Some(canon_a), Ok(canon_b)) = (a_canon, b.canonicalize()) {
        return canon_a == canon_b;
    }
    false
}

/// Executes macOS `/usr/bin/open` directly with raw `OsString` arguments (zero shell
/// interpolation) and extracts the first non-empty stderr line on failure.
pub(crate) fn run_open_command(args: &[OsString]) -> Result<(), String> {
    let output = Command::new("/usr/bin/open")
        .args(args)
        .output()
        .map_err(|err| err.to_string())?;

    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .map_or_else(
                || format!("exit status {}", output.status),
                ToOwned::to_owned,
            );
        Err(detail)
    }
}
