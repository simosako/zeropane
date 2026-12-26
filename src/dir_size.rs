//! On-demand, cooperatively cancellable off-UI-thread recursive directory size calculation.
//!
//! Uses an explicit stack-based `std::fs::read_dir` + `lstat` (`symlink_metadata`) traversal with
//! zero external dependencies and `#![deny(unsafe_code)]` compatibility:
//! - Sums logical byte sizes (`Metadata::len`, matching macOS Finder's primary size column and
//!   zeropane's existing file size formatting) and counts regular files across all entries
//!   including Unix dotfiles.
//! - Resolves a symlinked top-level target once, while never following symbolic links during
//!   recursion (preventing directory symlink cycles and external mount escapes).
//! - Deduplicates hard-linked files (`nlink > 1`) by `(st_dev, st_ino)` without inserting ordinary
//!   single-link (`nlink == 1`) files into any tracking set.
//! - Enforces a strict same-volume (`st_dev`) boundary relative to the calculation root so
//!   traversing `/` never descends into `/Volumes/*` or virtual filesystems.
//! - Skips unreadable subdirectories gracefully, recording `skipped_dirs` so callers can surface
//!   partial-result indicators (`~`).

use std::collections::HashSet;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::ops::TransferControl;

/// Minimum interval between progress updates emitted from directory size worker threads.
pub const DIR_SIZE_PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

/// Completed recursive size measurement for a single directory, `.app` bundle, or pane root.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DirSizeResult {
    /// Total logical size of counted regular files in bytes (`st_size`).
    pub bytes: u64,
    /// Total number of counted regular files.
    pub file_count: u64,
    /// Number of unreadable directories or entries skipped due to filesystem errors.
    pub skipped_dirs: u64,
}

impl DirSizeResult {
    /// Returns `true` when one or more subdirectories or entries could not be read.
    #[must_use]
    pub const fn is_partial(self) -> bool {
        self.skipped_dirs > 0
    }
}

/// Throttled running totals emitted while a directory size calculation is in flight.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DirSizeProgress {
    pub bytes_so_far: u64,
    pub files_so_far: u64,
}

/// Result of a single-pass active-pane directory traversal containing both the overall pane
/// directory total and every immediate child directory / `.app` bundle subtotal.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PaneDirSizeResult {
    pub total: DirSizeResult,
    pub child_sizes: Vec<(PathBuf, DirSizeResult)>,
}

/// Computes the recursive logical size of `root` cooperatively off the UI thread.
///
/// Returns `None` immediately if `control` is cancelled before completion.
pub fn calculate_dir_size<F>(
    root: &Path,
    control: &TransferControl,
    mut on_progress: F,
) -> Option<DirSizeResult>
where
    F: FnMut(DirSizeProgress),
{
    let mut last_emit = Instant::now();
    calculate_dir_size_with_offset(root, control, 0, 0, &mut last_emit, &mut on_progress)
}

/// Number of directory entries visited between `Instant::elapsed()` checks so progress emission
/// stays responsive even in symlink-heavy or empty-directory trees without calling `Instant::now()`
/// on every single file.
const PROGRESS_CHECK_STRIDE: u64 = 128;

struct ProgressTracker<'a, F> {
    last_emit: &'a mut Instant,
    visited: u64,
    on_progress: &'a mut F,
}

impl<'a, F: FnMut(DirSizeProgress)> ProgressTracker<'a, F> {
    fn new(last_emit: &'a mut Instant, on_progress: &'a mut F) -> Self {
        Self {
            last_emit,
            visited: 0,
            on_progress,
        }
    }

    fn tick(&mut self, bytes_so_far: u64, files_so_far: u64) {
        self.visited = self.visited.wrapping_add(1);
        if self.visited.is_multiple_of(PROGRESS_CHECK_STRIDE)
            && self.last_emit.elapsed() >= DIR_SIZE_PROGRESS_INTERVAL
        {
            *self.last_emit = Instant::now();
            (self.on_progress)(DirSizeProgress {
                bytes_so_far,
                files_so_far,
            });
        }
    }
}

/// Shared iterative DFS walker over `root_dir`, accumulating into `local` (with `local_inodes`
/// hardlink dedup) and optionally into `pane_total` (with `pane_inodes` global hardlink dedup).
///
/// Uses `DirEntry::file_type()` and `DirEntry::metadata()` (which calls `lstat` on macOS without
/// allocating a `PathBuf`), allocating a `PathBuf` only for same-device subdirectories pushed onto
/// the DFS stack.
#[allow(clippy::too_many_arguments)]
fn walk_directory_subtree<F>(
    root_dir: PathBuf,
    root_dev: u64,
    control: &TransferControl,
    local: &mut DirSizeResult,
    local_inodes: &mut HashSet<(u64, u64)>,
    mut pane_total: Option<(&mut DirSizeResult, &mut HashSet<(u64, u64)>)>,
    bytes_offset: u64,
    files_offset: u64,
    tracker: &mut ProgressTracker<'_, F>,
) -> Option<()>
where
    F: FnMut(DirSizeProgress),
{
    let mut stack: Vec<PathBuf> = vec![root_dir];

    while let Some(dir) = stack.pop() {
        if control.is_cancelled() {
            return None;
        }

        let Ok(entries) = fs::read_dir(&dir) else {
            local.skipped_dirs = local.skipped_dirs.saturating_add(1);
            if let Some((total, _)) = pane_total.as_mut() {
                total.skipped_dirs = total.skipped_dirs.saturating_add(1);
            }
            continue;
        };

        for entry_res in entries {
            if control.is_cancelled() {
                return None;
            }

            let Ok(entry) = entry_res else {
                local.skipped_dirs = local.skipped_dirs.saturating_add(1);
                if let Some((total, _)) = pane_total.as_mut() {
                    total.skipped_dirs = total.skipped_dirs.saturating_add(1);
                }
                continue;
            };

            // Fast path: `dirent.d_type` skips symlinks with zero syscalls and zero allocations.
            if entry.file_type().is_ok_and(|ft| ft.is_symlink()) {
                let (cur_bytes, cur_files) = match pane_total.as_ref() {
                    Some((total, _)) => (total.bytes, total.file_count),
                    None => (
                        bytes_offset.saturating_add(local.bytes),
                        files_offset.saturating_add(local.file_count),
                    ),
                };
                tracker.tick(cur_bytes, cur_files);
                continue;
            }

            // `DirEntry::metadata()` uses `lstat` on Unix/macOS without allocating a `PathBuf`.
            let Ok(meta) = entry.metadata() else {
                local.skipped_dirs = local.skipped_dirs.saturating_add(1);
                if let Some((total, _)) = pane_total.as_mut() {
                    total.skipped_dirs = total.skipped_dirs.saturating_add(1);
                }
                continue;
            };

            let ft = meta.file_type();
            if ft.is_dir() {
                if meta.dev() == root_dev {
                    stack.push(entry.path());
                }
            } else if ft.is_file() {
                let len = meta.len();
                let nlink = meta.nlink();
                let inode_key = (meta.dev(), meta.ino());

                if nlink == 1 || local_inodes.insert(inode_key) {
                    local.bytes = local.bytes.saturating_add(len);
                    local.file_count = local.file_count.saturating_add(1);
                }
                if let Some((total, total_inodes)) = pane_total.as_mut()
                    && (nlink == 1 || total_inodes.insert(inode_key))
                {
                    total.bytes = total.bytes.saturating_add(len);
                    total.file_count = total.file_count.saturating_add(1);
                }
            }

            let (cur_bytes, cur_files) = match pane_total.as_ref() {
                Some((total, _)) => (total.bytes, total.file_count),
                None => (
                    bytes_offset.saturating_add(local.bytes),
                    files_offset.saturating_add(local.file_count),
                ),
            };
            tracker.tick(cur_bytes, cur_files);
        }
    }

    Some(())
}

fn calculate_dir_size_with_offset<F>(
    root: &Path,
    control: &TransferControl,
    bytes_offset: u64,
    files_offset: u64,
    last_emit: &mut Instant,
    on_progress: &mut F,
) -> Option<DirSizeResult>
where
    F: FnMut(DirSizeProgress),
{
    if control.is_cancelled() {
        return None;
    }

    // Resolve the explicitly requested root once so targeting a symlinked folder works naturally.
    let Ok(root_meta) = fs::metadata(root) else {
        return Some(DirSizeResult {
            bytes: 0,
            file_count: 0,
            skipped_dirs: 1,
        });
    };

    if !root_meta.is_dir() {
        return Some(if root_meta.is_file() {
            DirSizeResult {
                bytes: root_meta.len(),
                file_count: 1,
                skipped_dirs: 0,
            }
        } else {
            DirSizeResult::default()
        });
    }

    let root_dev = root_meta.dev();
    let mut result = DirSizeResult::default();
    let mut seen_inodes: HashSet<(u64, u64)> = HashSet::new();
    let mut tracker = ProgressTracker::new(last_emit, on_progress);

    walk_directory_subtree(
        root.to_path_buf(),
        root_dev,
        control,
        &mut result,
        &mut seen_inodes,
        None,
        bytes_offset,
        files_offset,
        &mut tracker,
    )?;

    Some(result)
}

/// Computes recursive logical sizes for a batch of selected directory / `.app` bundle targets.
///
/// Emits cumulative throttled progress across all targets and returns `None` immediately on
/// cancellation.
pub fn calculate_entries_sizes<F>(
    targets: &[PathBuf],
    control: &TransferControl,
    mut on_progress: F,
) -> Option<Vec<(PathBuf, DirSizeResult)>>
where
    F: FnMut(DirSizeProgress),
{
    let mut results = Vec::with_capacity(targets.len());
    let mut cumulative_bytes = 0u64;
    let mut cumulative_files = 0u64;
    let mut last_emit = Instant::now();

    for target in targets {
        let size = calculate_dir_size_with_offset(
            target,
            control,
            cumulative_bytes,
            cumulative_files,
            &mut last_emit,
            &mut on_progress,
        )?;
        cumulative_bytes = cumulative_bytes.saturating_add(size.bytes);
        cumulative_files = cumulative_files.saturating_add(size.file_count);
        results.push((target.clone(), size));
    }

    Some(results)
}

/// Computes the total recursive logical size of `cwd` and the subtotal for every immediate child
/// directory or `.app` bundle in a single filesystem traversal pass.
///
/// Hard-linked files (`nlink > 1`) are deduplicated independently per immediate child bucket (so
/// each displayed child size is self-consistent) and globally for `total` (so sibling hardlinks
/// are not double-counted in the overall directory total). Returns `None` on cancellation.
pub fn calculate_pane_directory<F>(
    cwd: &Path,
    control: &TransferControl,
    mut on_progress: F,
) -> Option<PaneDirSizeResult>
where
    F: FnMut(DirSizeProgress),
{
    if control.is_cancelled() {
        return None;
    }

    let Ok(root_meta) = fs::metadata(cwd) else {
        return Some(PaneDirSizeResult {
            total: DirSizeResult {
                bytes: 0,
                file_count: 0,
                skipped_dirs: 1,
            },
            child_sizes: Vec::new(),
        });
    };

    if !root_meta.is_dir() {
        return Some(PaneDirSizeResult::default());
    }

    let root_dev = root_meta.dev();
    let mut total = DirSizeResult::default();
    let mut total_seen_inodes: HashSet<(u64, u64)> = HashSet::new();
    let mut child_seen_inodes: HashSet<(u64, u64)> = HashSet::new();
    let mut child_buckets: Vec<(PathBuf, DirSizeResult)> = Vec::new();
    let mut last_emit = Instant::now();
    let mut tracker = ProgressTracker::new(&mut last_emit, &mut on_progress);

    let Ok(top_entries) = fs::read_dir(cwd) else {
        return Some(PaneDirSizeResult {
            total: DirSizeResult {
                bytes: 0,
                file_count: 0,
                skipped_dirs: 1,
            },
            child_sizes: Vec::new(),
        });
    };

    for entry_res in top_entries {
        if control.is_cancelled() {
            return None;
        }

        let Ok(entry) = entry_res else {
            total.skipped_dirs = total.skipped_dirs.saturating_add(1);
            continue;
        };

        if entry.file_type().is_ok_and(|ft| ft.is_symlink()) {
            tracker.tick(total.bytes, total.file_count);
            continue;
        }

        let Ok(meta) = entry.metadata() else {
            total.skipped_dirs = total.skipped_dirs.saturating_add(1);
            continue;
        };

        let ft = meta.file_type();
        if ft.is_dir() {
            if meta.dev() == root_dev {
                child_buckets.push((entry.path(), DirSizeResult::default()));
            }
        } else if ft.is_file()
            && (meta.nlink() == 1 || total_seen_inodes.insert((meta.dev(), meta.ino())))
        {
            total.bytes = total.bytes.saturating_add(meta.len());
            total.file_count = total.file_count.saturating_add(1);
        }

        tracker.tick(total.bytes, total.file_count);
    }

    // Traverse each immediate child directory sequentially, reusing a single per-child inode set
    // so completed child buckets retain zero extra tracking memory.
    for (child_path, bucket) in &mut child_buckets {
        child_seen_inodes.clear();
        walk_directory_subtree(
            child_path.clone(),
            root_dev,
            control,
            bucket,
            &mut child_seen_inodes,
            Some((&mut total, &mut total_seen_inodes)),
            0,
            0,
            &mut tracker,
        )?;
    }

    Some(PaneDirSizeResult {
        total,
        child_sizes: child_buckets,
    })
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::{PermissionsExt, symlink};

    use crate::test_support::TestDir;

    use super::*;

    #[test]
    fn calculate_dir_size_sums_nested_files_and_includes_dotfiles() {
        let dir = TestDir::new("dir-size-nested");
        fs::create_dir_all(dir.join("sub/.hidden_dir")).expect("create subdirs");
        fs::write(dir.join("a.txt"), vec![b'a'; 120]).expect("write a");
        fs::write(dir.join(".env"), vec![b'b'; 80]).expect("write .env");
        fs::write(dir.join("sub/b.bin"), vec![b'c'; 300]).expect("write b");
        fs::write(dir.join("sub/.hidden_dir/secret"), vec![b'd'; 50]).expect("write secret");

        let control = TransferControl::new();
        let res = calculate_dir_size(&dir, &control, |_| {}).expect("completed");
        assert_eq!(
            res,
            DirSizeResult {
                bytes: 550,
                file_count: 4,
                skipped_dirs: 0,
            }
        );
        assert!(!res.is_partial());
    }

    #[test]
    fn calculate_dir_size_does_not_follow_nested_symlinks_but_resolves_root_symlink() {
        let dir = TestDir::new("dir-size-symlinks");
        let real = dir.join("real");
        let external = dir.join("external");
        fs::create_dir_all(&real).expect("create real");
        fs::create_dir_all(&external).expect("create external");
        fs::write(real.join("inside.txt"), vec![b'x'; 200]).expect("write inside");
        fs::write(external.join("outside.txt"), vec![b'y'; 5_000]).expect("write outside");

        // Create a symlink loop back to `real` and a symlink pointing outside `real`.
        symlink(&real, real.join("loop_link")).expect("create loop symlink");
        symlink(&external, real.join("ext_link")).expect("create external symlink");
        // Create a top-level symlink targeting `real`.
        let root_link = dir.join("link_to_real");
        symlink(&real, &root_link).expect("create root symlink");

        let control = TransferControl::new();
        let direct = calculate_dir_size(&real, &control, |_| {}).expect("direct completed");
        assert_eq!(direct.bytes, 200);
        assert_eq!(direct.file_count, 1);

        let via_root_link =
            calculate_dir_size(&root_link, &control, |_| {}).expect("root symlink completed");
        assert_eq!(via_root_link.bytes, 200);
        assert_eq!(via_root_link.file_count, 1);
    }

    #[test]
    fn calculate_dir_size_deduplicates_hard_links() {
        let dir = TestDir::new("dir-size-hardlink");
        let original = dir.join("original.bin");
        let link = dir.join("hardlink.bin");
        fs::write(&original, vec![b'z'; 1_024]).expect("write original");
        fs::hard_link(&original, &link).expect("create hard link");

        let control = TransferControl::new();
        let res = calculate_dir_size(&dir, &control, |_| {}).expect("completed");
        assert_eq!(res.bytes, 1_024);
        assert_eq!(res.file_count, 1);
    }

    #[test]
    fn calculate_dir_size_skips_unreadable_subdirs_and_marks_partial() {
        let dir = TestDir::new("dir-size-perms");
        let readable = dir.join("readable");
        let locked = dir.join("locked");
        fs::create_dir_all(&readable).expect("create readable");
        fs::create_dir_all(&locked).expect("create locked");
        fs::write(readable.join("ok.txt"), vec![b'k'; 250]).expect("write ok");
        fs::write(locked.join("secret.txt"), vec![b's'; 900]).expect("write secret");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).expect("chmod 000");

        let control = TransferControl::new();
        let res = calculate_dir_size(&dir, &control, |_| {}).expect("completed");

        // Restore permissions before assertions so cleanup always succeeds.
        let _ = fs::set_permissions(&locked, fs::Permissions::from_mode(0o755));

        assert_eq!(res.bytes, 250);
        assert_eq!(res.file_count, 1);
        assert_eq!(res.skipped_dirs, 1);
        assert!(res.is_partial());
    }

    #[test]
    fn calculate_dir_size_returns_none_when_cancelled() {
        let dir = TestDir::new("dir-size-cancel");
        fs::write(dir.join("file.txt"), b"hello").expect("write file");

        let control = TransferControl::new();
        control.cancel();
        assert_eq!(calculate_dir_size(&dir, &control, |_| {}), None);
    }

    #[test]
    fn calculate_entries_sizes_handles_multiple_targets_and_cancellation() {
        let dir = TestDir::new("dir-size-batch");
        let a = dir.join("alpha");
        let b = dir.join("Beta.app");
        fs::create_dir_all(a.join("nested")).expect("create alpha");
        fs::create_dir_all(b.join("Contents/MacOS")).expect("create app");
        fs::write(a.join("nested/one.bin"), vec![1u8; 400]).expect("write one");
        fs::write(b.join("Contents/MacOS/Beta"), vec![2u8; 600]).expect("write app bin");

        let targets = vec![a.clone(), b.clone()];
        let control = TransferControl::new();
        let results = calculate_entries_sizes(&targets, &control, |_| {}).expect("batch completed");
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].0, a);
        assert_eq!(results[0].1.bytes, 400);
        assert_eq!(results[1].0, b);
        assert_eq!(results[1].1.bytes, 600);

        control.cancel();
        assert_eq!(calculate_entries_sizes(&targets, &control, |_| {}), None);
    }

    #[test]
    fn calculate_pane_directory_computes_total_and_immediate_children_in_one_pass() {
        let dir = TestDir::new("dir-size-pane");
        let sub_a = dir.join("sub_a");
        let sub_b = dir.join("sub_b");
        let app = dir.join("Demo.app");
        let locked = sub_b.join("locked");
        fs::create_dir_all(&sub_a).expect("create sub_a");
        fs::create_dir_all(&locked).expect("create locked");
        fs::create_dir_all(app.join("Contents")).expect("create app");

        // Top-level file + hidden file
        fs::write(dir.join("root.txt"), vec![0u8; 100]).expect("write root");
        fs::write(dir.join(".hidden"), vec![0u8; 50]).expect("write hidden");
        // Hardlink shared across sub_a and sub_b (each child reports 500, total counts once!)
        let shared_a = sub_a.join("shared.bin");
        let shared_b = sub_b.join("shared.bin");
        fs::write(&shared_a, vec![1u8; 500]).expect("write shared");
        fs::hard_link(&shared_a, &shared_b).expect("hardlink across siblings");
        fs::write(sub_a.join("extra.txt"), vec![2u8; 200]).expect("write extra");
        fs::write(app.join("Contents/Info.plist"), vec![3u8; 300]).expect("write plist");
        fs::write(locked.join("denied.txt"), vec![4u8; 999]).expect("write denied");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).expect("chmod 000");

        let control = TransferControl::new();
        let pane_res = calculate_pane_directory(&dir, &control, |_| {}).expect("pane completed");

        let _ = fs::set_permissions(&locked, fs::Permissions::from_mode(0o755));

        // Total: root(100) + .hidden(50) + shared(500 once) + extra(200) + plist(300) = 1150
        assert_eq!(pane_res.total.bytes, 1_150);
        assert_eq!(pane_res.total.file_count, 5);
        assert_eq!(pane_res.total.skipped_dirs, 1);
        assert!(pane_res.total.is_partial());

        let find_child = |p: &Path| {
            pane_res
                .child_sizes
                .iter()
                .find(|(path, _)| path == p)
                .map(|(_, r)| *r)
                .expect("child size present")
        };

        let a_res = find_child(&sub_a);
        assert_eq!(a_res.bytes, 700);
        assert_eq!(a_res.file_count, 2);
        assert!(!a_res.is_partial());

        let b_res = find_child(&sub_b);
        assert_eq!(b_res.bytes, 500);
        assert_eq!(b_res.file_count, 1);
        assert_eq!(b_res.skipped_dirs, 1);
        assert!(b_res.is_partial());

        let app_res = find_child(&app);
        assert_eq!(app_res.bytes, 300);
        assert_eq!(app_res.file_count, 1);
        assert!(!app_res.is_partial());

        control.cancel();
        assert_eq!(calculate_pane_directory(&dir, &control, |_| {}), None);
    }
}
