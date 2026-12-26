//! Lightweight macOS Finder integration helpers: plain-text POSIX path formatting and
//! off-UI-thread `/usr/bin/open` / `/usr/bin/open -R` launching.

#[cfg(test)]
use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::fs::entry_display_name;

/// Maximum number of entries passed directly to `/usr/bin/open -R` in one batch.
///
/// Larger selections fall back to opening the pane's current directory in Finder so extremely
/// large batches cannot stall Finder or approach OS argument limits.
pub const MAX_REVEAL_BATCH: usize = 100;

/// Structured failure returned when launching Finder off the UI thread fails.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FinderLaunchError {
    /// No target paths were provided to reveal.
    NoTargets,
    /// A requested reveal target no longer exists on disk.
    PathNotFound { path: PathBuf },
    /// A requested directory to open is missing or not a directory.
    DirNotFound { dir: PathBuf },
    /// Invoking `/usr/bin/open` failed or returned a non-zero exit status.
    LaunchFailed { detail: String },
}

impl fmt::Display for FinderLaunchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoTargets => write!(f, "Cannot reveal in Finder: no item selected"),
            Self::PathNotFound { path } => {
                let name = entry_display_name(path);
                write!(f, "Cannot reveal in Finder: \"{name}\" no longer exists")
            }
            Self::DirNotFound { dir } => {
                write!(
                    f,
                    "Cannot open in Finder: folder no longer exists ({})",
                    dir.display()
                )
            }
            Self::LaunchFailed { detail } => {
                write!(f, "Could not open Finder: {detail}")
            }
        }
    }
}

impl std::error::Error for FinderLaunchError {}

/// Formats one or more filesystem paths as newline-separated absolute POSIX paths for
/// plain-text clipboard copying (`⌥⌘C`), matching macOS Finder's "Copy as Pathname" format.
#[cfg(test)]
#[must_use]
pub fn format_paths_for_clipboard(paths: &[PathBuf]) -> String {
    if paths.is_empty() {
        return String::new();
    }
    let estimated_len: usize = paths
        .iter()
        .map(|p| p.as_os_str().len())
        .sum::<usize>()
        .saturating_add(paths.len().saturating_sub(1));
    let mut out = String::with_capacity(estimated_len);
    for (idx, path) in paths.iter().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        out.push_str(&path.to_string_lossy());
    }
    out
}

/// Builds the argument vector for `/usr/bin/open` to reveal `paths` in macOS Finder (`-R`).
#[cfg(test)]
#[must_use]
fn build_reveal_args(paths: &[PathBuf]) -> Vec<OsString> {
    let mut args = Vec::with_capacity(paths.len() + 1);
    args.push(OsString::from("-R"));
    for path in paths {
        args.push(path.as_os_str().to_os_string());
    }
    args
}

/// Builds the argument vector for `/usr/bin/open` to open directory `dir` in macOS Finder.
#[cfg(test)]
#[must_use]
fn build_open_dir_args(dir: &Path) -> Vec<OsString> {
    vec![dir.as_os_str().to_os_string()]
}

/// Validates that `paths` is non-empty and that every entry exists on disk (using
/// `symlink_metadata` so dangling symlinks remain revealable in Finder).
fn validate_reveal_targets(paths: &[PathBuf]) -> Result<(), FinderLaunchError> {
    if paths.is_empty() {
        return Err(FinderLaunchError::NoTargets);
    }
    for path in paths {
        if fs::symlink_metadata(path).is_err() {
            return Err(FinderLaunchError::PathNotFound { path: path.clone() });
        }
    }
    Ok(())
}

/// Validates that `dir` exists and is a directory before opening it in Finder.
fn validate_open_dir_target(dir: &Path) -> Result<(), FinderLaunchError> {
    if !dir.is_dir() {
        return Err(FinderLaunchError::DirNotFound {
            dir: dir.to_path_buf(),
        });
    }
    Ok(())
}

fn run_open_command(cmd: &mut Command) -> Result<(), FinderLaunchError> {
    let output = cmd
        .output()
        .map_err(|err| FinderLaunchError::LaunchFailed {
            detail: err.to_string(),
        })?;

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
        Err(FinderLaunchError::LaunchFailed { detail })
    }
}

/// Reveals `paths` in macOS Finder via `/usr/bin/open -R`. Intended to run off the UI thread.
pub fn reveal_in_finder(paths: &[PathBuf]) -> Result<(), FinderLaunchError> {
    validate_reveal_targets(paths)?;
    let mut cmd = Command::new("/usr/bin/open");
    cmd.arg("-R").args(paths);
    run_open_command(&mut cmd)
}

/// Opens `dir` in macOS Finder via `/usr/bin/open`. Intended to run off the UI thread.
pub fn open_dir_in_finder(dir: &Path) -> Result<(), FinderLaunchError> {
    validate_open_dir_target(dir)?;
    let mut cmd = Command::new("/usr/bin/open");
    cmd.arg(dir);
    run_open_command(&mut cmd)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;
    use crate::test_support::TestDir;

    #[test]
    fn format_paths_for_clipboard_handles_empty_single_and_multi_paths() {
        assert_eq!(format_paths_for_clipboard(&[]), "");
        assert_eq!(
            format_paths_for_clipboard(&[PathBuf::from("/Users/demo/My File.txt")]),
            "/Users/demo/My File.txt"
        );
        assert_eq!(
            format_paths_for_clipboard(&[
                PathBuf::from("/Users/demo/alpha.rs"),
                PathBuf::from("/Users/demo/ドキュメント/メモ.md"),
                PathBuf::from("/Applications/Safari.app"),
            ]),
            "/Users/demo/alpha.rs\n/Users/demo/ドキュメント/メモ.md\n/Applications/Safari.app"
        );
    }

    #[test]
    fn build_reveal_and_open_dir_args_preserve_spaces_and_unicode() {
        let reveal_paths = vec![
            PathBuf::from("/Users/demo/My Folder/a b.txt"),
            PathBuf::from("/Users/demo/日本語.pdf"),
        ];
        assert_eq!(
            build_reveal_args(&reveal_paths),
            vec![
                OsString::from("-R"),
                OsString::from("/Users/demo/My Folder/a b.txt"),
                OsString::from("/Users/demo/日本語.pdf"),
            ]
        );

        let dir = Path::new("/Users/demo/My Folder");
        assert_eq!(
            build_open_dir_args(dir),
            vec![OsString::from("/Users/demo/My Folder")]
        );
    }

    #[test]
    fn validate_reveal_targets_accepts_regular_files_and_broken_symlinks_and_rejects_missing() {
        let dir = TestDir::new("finder-validate");
        let file = dir.path().join("notes.txt");
        fs::write(&file, b"hello").expect("write test file");

        let broken_link = dir.path().join("dangling-link");
        symlink(dir.path().join("does-not-exist"), &broken_link).expect("create dangling symlink");

        assert_eq!(reveal_in_finder(&[]), Err(FinderLaunchError::NoTargets));
        assert_eq!(
            validate_reveal_targets(&[file.clone(), broken_link.clone()]),
            Ok(())
        );

        let missing = dir.path().join("gone.txt");
        assert_eq!(
            reveal_in_finder(std::slice::from_ref(&missing)),
            Err(FinderLaunchError::PathNotFound {
                path: missing.clone()
            })
        );
        assert!(
            FinderLaunchError::PathNotFound { path: missing }
                .to_string()
                .contains("\"gone.txt\" no longer exists")
        );
    }

    #[test]
    fn open_dir_in_finder_rejects_missing_and_non_directory_targets() {
        let dir = TestDir::new("finder-open-dir");
        let file = dir.path().join("plain.txt");
        fs::write(&file, b"x").expect("write file");
        let missing = dir.path().join("missing-dir");

        assert_eq!(validate_open_dir_target(dir.path()), Ok(()));
        assert_eq!(
            open_dir_in_finder(&file),
            Err(FinderLaunchError::DirNotFound { dir: file })
        );
        assert_eq!(
            open_dir_in_finder(&missing),
            Err(FinderLaunchError::DirNotFound {
                dir: missing.clone()
            })
        );
        assert!(
            FinderLaunchError::DirNotFound { dir: missing }
                .to_string()
                .contains("folder no longer exists")
        );
        assert_eq!(
            FinderLaunchError::LaunchFailed {
                detail: "exit status 1".to_owned()
            }
            .to_string(),
            "Could not open Finder: exit status 1"
        );
    }
}
