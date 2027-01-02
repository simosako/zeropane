use std::fs::File;

use super::media::load_pdf_preview_with_limit;
use super::rich::{contains_ansi_csi, write_diff_summary};
use super::zip::{
    ZIP_CD_HEADER_SIG, ZIP_EOCD_SIG, ZIP64_EOCD_SIG, ZIP64_EXTRA_ID, ZIP64_LOCATOR_SIG,
    read_zip_central_directory_with_limits,
};
use super::*;
use crate::fs::format_posix_permissions;
use crate::test_support::{TestDir, build_test_pdf};

const DUMMY_LOCAL_HEADER: &[u8] = b"PK\x03\x04dummy-local-entry-payload-bytes";

#[test]
fn classify_path_routes_code_markdown_images_pdf_archives_and_metadata() {
    for (path, expected_label) in [
        ("/work/main.rs", "Rust source file"),
        ("/work/Cargo.toml", "TOML configuration"),
        ("/work/Cargo.lock", "Cargo lockfile"),
    ] {
        assert!(
            matches!(
                classify_path(Path::new(path), EntryKind::File),
                PreviewKind::Code { kind_label, .. } if kind_label == expected_label
            ),
            "expected Code({expected_label}) for {path}"
        );
    }

    for (path, entry_kind, expected) in [
        (
            "/work/photo.JPG",
            EntryKind::File,
            PreviewKind::Image {
                kind_label: "JPEG image",
            },
        ),
        (
            "/work/logo.svg",
            EntryKind::File,
            PreviewKind::Image {
                kind_label: "SVG vector image",
            },
        ),
        (
            "/Applications/AppIcon.icns",
            EntryKind::File,
            PreviewKind::Image {
                kind_label: "macOS Icon",
            },
        ),
        (
            "/Applications/APPICON.ICNS",
            EntryKind::File,
            PreviewKind::Image {
                kind_label: "macOS Icon",
            },
        ),
        (
            "/docs/manual.pdf",
            EntryKind::File,
            PreviewKind::Pdf {
                kind_label: "PDF document",
            },
        ),
        (
            "/docs/REPORT.PDF",
            EntryKind::File,
            PreviewKind::Pdf {
                kind_label: "PDF document",
            },
        ),
        (
            "/work/README.txt",
            EntryKind::File,
            PreviewKind::PlainText {
                kind_label: "Plain text",
            },
        ),
        (
            "/work/README.MD",
            EntryKind::File,
            PreviewKind::Markdown {
                kind_label: "Markdown document",
            },
        ),
        (
            "/work/guide.markdown",
            EntryKind::File,
            PreviewKind::Markdown {
                kind_label: "Markdown document",
            },
        ),
        (
            "/docs/flow.mmd",
            EntryKind::File,
            PreviewKind::Mermaid {
                kind_label: "Mermaid diagram",
            },
        ),
        (
            "/docs/ARCH.MERMAID",
            EntryKind::File,
            PreviewKind::Mermaid {
                kind_label: "Mermaid diagram",
            },
        ),
        (
            "/work/fix.diff",
            EntryKind::File,
            PreviewKind::Diff {
                kind_label: "Diff patch",
            },
        ),
        (
            "/work/CHANGE.PATCH",
            EntryKind::File,
            PreviewKind::Diff {
                kind_label: "Diff patch",
            },
        ),
        (
            "/logs/build.ansi",
            EntryKind::File,
            PreviewKind::AnsiLog {
                kind_label: "ANSI log",
            },
        ),
        (
            "/logs/OUT.ANS",
            EntryKind::File,
            PreviewKind::AnsiLog {
                kind_label: "ANSI log",
            },
        ),
        (
            "/work/archive.ZIP",
            EntryKind::File,
            PreviewKind::Archive {
                kind_label: "ZIP archive",
            },
        ),
        (
            "/work/release.tar.gz",
            EntryKind::File,
            PreviewKind::Metadata {
                kind_label: "Archive file",
            },
        ),
        (
            "/work/bundle.7z",
            EntryKind::File,
            PreviewKind::Metadata {
                kind_label: "Archive file",
            },
        ),
        (
            "/work/zeropane.dmg",
            EntryKind::File,
            PreviewKind::Metadata {
                kind_label: "macOS Disk Image",
            },
        ),
        (
            "/Applications/Safari.app",
            EntryKind::AppBundle,
            PreviewKind::Metadata {
                kind_label: "macOS Application",
            },
        ),
        (
            "/work/src",
            EntryKind::Directory,
            PreviewKind::Metadata {
                kind_label: "Directory",
            },
        ),
    ] {
        assert_eq!(
            classify_path(Path::new(path), entry_kind),
            expected,
            "unexpected classification for {path}"
        );
    }
}

#[test]
fn formatting_helpers_and_ansi_detection() {
    assert_eq!(format_posix_permissions(0o100_755), "rwxr-xr-x (0755)");
    assert_eq!(format_posix_permissions(0o100_644), "rw-r--r-- (0644)");
    assert_eq!(format_thousands(0), "0");
    assert_eq!(format_thousands(999), "999");
    assert_eq!(format_thousands(1_000), "1,000");
    assert_eq!(format_thousands(1_234_567), "1,234,567");
    let fmt_pages = |n: u64| {
        let mut s = String::new();
        write_count(&mut s, n, "page", "pages");
        s
    };
    assert_eq!(fmt_pages(1), "1 page");
    assert_eq!(fmt_pages(12), "12 pages");
    assert_eq!(fmt_pages(1_250), "1,250 pages");
    let fmt_diff = |files, add, del| {
        let mut s = String::new();
        write_diff_summary(&mut s, files, add, del);
        s
    };
    assert_eq!(fmt_diff(1, 2, 1), "1 file • +2 −1");
    assert_eq!(fmt_diff(3, 1_200, 45), "3 files • +1,200 −45");
    assert!(contains_ansi_csi("\x1b[32mPASS\x1b[0m"));
    assert!(!contains_ansi_csi("plain log line without escapes"));
}

#[test]
fn highlight_text_source_produces_colored_spans_and_handles_tabs_and_long_lines() {
    let src = "fn main() {\n\tlet msg = \"hello\";\n}\n";
    let rust_lang = Lang::from_name("rust").expect("rust lang");
    let preview = highlight_text_source(src, rust_lang, src.len() as u64, false);

    assert_eq!(preview.lines.len(), 3);
    assert_eq!(preview.lines[0].text, "fn main() {");
    assert!(
        !preview.lines[0].spans.is_empty(),
        "expected syntax highlight spans on Rust fn declaration"
    );
    // Tab expanded to 4 spaces
    assert_eq!(preview.lines[1].text, "    let msg = \"hello\";");
    assert!(
        preview.lines[1]
            .spans
            .iter()
            .all(|span| (span.end as usize) <= preview.lines[1].text.len()),
        "every span must stay within expanded UTF-8 line bounds"
    );

    // Plain text produces no syntax spans
    let plain = highlight_text_source("hello world", Lang::PLAIN, 11, false);
    assert_eq!(plain.lines.len(), 1);
    assert!(plain.lines[0].spans.is_empty());

    // Very long single line is capped cleanly at MAX_LINE_BYTES + ellipsis
    let long_line = "a".repeat(MAX_LINE_BYTES + 250);
    let capped = highlight_text_source(&long_line, Lang::PLAIN, long_line.len() as u64, false);
    assert!(capped.lines[0].text.ends_with('…'));
    assert_eq!(capped.lines[0].text.len(), MAX_LINE_BYTES + '…'.len_utf8());
}

#[test]
fn load_text_preview_enforces_256k_cap_utf8_boundary_and_binary_fallback() {
    let dir = TestDir::new("preview-text-cap");

    // Multi-byte UTF-8 file exceeding TEXT_PREVIEW_MAX_BYTES where cut lands mid-codepoint.
    let mut large = String::with_capacity(TEXT_PREVIEW_MAX_BYTES + 64);
    large.push('x'); // offset by 1 so 3-byte Japanese chars cross 256 KiB boundary
    while large.len() < TEXT_PREVIEW_MAX_BYTES + 30 {
        large.push('あ');
    }
    let large_path = dir.join("large.txt");
    fs::write(&large_path, large.as_bytes()).expect("write large utf8 file");

    let outcome = load_preview(&large_path, EntryKind::File, None, SystemTime::now());
    match outcome.payload {
        PreviewPayload::Text(text) => {
            assert!(text.truncated);
            assert!(text.shown_bytes <= TEXT_PREVIEW_MAX_BYTES);
            assert_eq!(text.total_bytes, large.len() as u64);
        }
        other => panic!("expected Text preview, got {other:?}"),
    }

    // Binary file with NUL bytes falls back to Metadata("Binary file")
    let bin_path = dir.join("payload.dat");
    fs::write(&bin_path, b"\x7fELF\x00\x01\x02binary").expect("write binary");
    let bin_outcome = load_preview(&bin_path, EntryKind::File, None, SystemTime::now());
    match bin_outcome.payload {
        PreviewPayload::Metadata(meta) => {
            assert_eq!(meta.kind_label, "Binary file");
            assert!(meta.note.is_some());
        }
        other => panic!("expected Metadata fallback for binary, got {other:?}"),
    }
}

#[test]
fn load_metadata_handles_directories_apps_and_missing_paths() {
    let dir = TestDir::new("preview-meta");
    fs::write(dir.join("a.txt"), b"hello").expect("write a.txt");
    fs::write(dir.join("b.txt"), b"world").expect("write b.txt");
    let app_dir = dir.join("Demo.app");
    fs::create_dir(&app_dir).expect("create app dir");

    let dir_outcome = load_preview(&dir, EntryKind::Directory, None, SystemTime::now());
    match dir_outcome.payload {
        PreviewPayload::Metadata(meta) => {
            assert_eq!(meta.kind_label, "Directory");
            assert_eq!(meta.item_count_label.as_deref(), Some("3 items"));
            assert!(meta.permissions_label.contains('('));
        }
        other => panic!("expected directory metadata, got {other:?}"),
    }

    let app_outcome = load_preview(&app_dir, EntryKind::AppBundle, None, SystemTime::now());
    match app_outcome.payload {
        PreviewPayload::Metadata(meta) => {
            assert_eq!(meta.kind_label, "macOS Application");
            assert_eq!(meta.item_count_label, None);
        }
        other => panic!("expected app metadata, got {other:?}"),
    }

    let missing = dir.join("does-not-exist.rs");
    let err_outcome = load_preview(&missing, EntryKind::File, None, SystemTime::now());
    match err_outcome.payload {
        PreviewPayload::Error(msg) => assert!(msg.contains("Item not found")),
        other => panic!("expected Error for missing path, got {other:?}"),
    }
}

struct SyntheticZipEntry<'a> {
    name: &'a [u8],
    flags: u16,
    compressed_size: u64,
    uncompressed_size: u64,
    version_made_by: u16,
    external_attrs: u32,
    force_zip64_extra: bool,
}

impl<'a> SyntheticZipEntry<'a> {
    fn file(name: &'a [u8], compressed_size: u64, uncompressed_size: u64) -> Self {
        Self {
            name,
            flags: 0x0800,
            compressed_size,
            uncompressed_size,
            version_made_by: 3 << 8,
            external_attrs: 0o100_644 << 16,
            force_zip64_extra: false,
        }
    }

    fn dir(name: &'a [u8]) -> Self {
        Self {
            name,
            flags: 0x0800,
            compressed_size: 0,
            uncompressed_size: 0,
            version_made_by: 3 << 8,
            external_attrs: 0o040_755 << 16,
            force_zip64_extra: false,
        }
    }
}

fn build_synthetic_zip(
    entries: &[SyntheticZipEntry<'_>],
    force_zip64_eocd: bool,
    disk_number: u16,
    comment: &[u8],
) -> Vec<u8> {
    let mut cd = Vec::new();
    for entry in entries {
        let need_uncomp64 =
            entry.force_zip64_extra || entry.uncompressed_size >= u64::from(u32::MAX);
        let need_comp64 = entry.force_zip64_extra || entry.compressed_size >= u64::from(u32::MAX);
        let mut extra = Vec::new();
        if need_uncomp64 || need_comp64 {
            let mut z64 = Vec::new();
            if need_uncomp64 {
                z64.extend_from_slice(&entry.uncompressed_size.to_le_bytes());
            }
            if need_comp64 {
                z64.extend_from_slice(&entry.compressed_size.to_le_bytes());
            }
            extra.extend_from_slice(&ZIP64_EXTRA_ID.to_le_bytes());
            extra.extend_from_slice(&(z64.len() as u16).to_le_bytes());
            extra.extend_from_slice(&z64);
        }

        let comp_u32 = if need_comp64 {
            u32::MAX
        } else {
            entry.compressed_size as u32
        };
        let uncomp_u32 = if need_uncomp64 {
            u32::MAX
        } else {
            entry.uncompressed_size as u32
        };

        cd.extend_from_slice(&ZIP_CD_HEADER_SIG.to_le_bytes());
        cd.extend_from_slice(&entry.version_made_by.to_le_bytes());
        cd.extend_from_slice(&20u16.to_le_bytes()); // version needed
        cd.extend_from_slice(&entry.flags.to_le_bytes());
        cd.extend_from_slice(&8u16.to_le_bytes()); // deflate
        cd.extend_from_slice(&0u16.to_le_bytes()); // mod time
        cd.extend_from_slice(&0u16.to_le_bytes()); // mod date
        cd.extend_from_slice(&0u32.to_le_bytes()); // crc32
        cd.extend_from_slice(&comp_u32.to_le_bytes());
        cd.extend_from_slice(&uncomp_u32.to_le_bytes());
        cd.extend_from_slice(&(entry.name.len() as u16).to_le_bytes());
        cd.extend_from_slice(&(extra.len() as u16).to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes()); // comment len
        cd.extend_from_slice(&0u16.to_le_bytes()); // disk start
        cd.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
        cd.extend_from_slice(&entry.external_attrs.to_le_bytes());
        cd.extend_from_slice(&0u32.to_le_bytes()); // local header offset
        cd.extend_from_slice(entry.name);
        cd.extend_from_slice(&extra);
    }

    let mut out = Vec::new();
    if !entries.is_empty() {
        // Simulate local file headers + compressed payloads preceding the Central Directory.
        out.extend_from_slice(DUMMY_LOCAL_HEADER);
    }
    let cd_offset = out.len() as u64;
    let cd_size = cd.len() as u64;
    out.extend_from_slice(&cd);

    let use_zip64 = force_zip64_eocd || entries.len() >= usize::from(u16::MAX);
    if use_zip64 {
        let zip64_eocd_offset = out.len() as u64;
        out.extend_from_slice(&ZIP64_EOCD_SIG.to_le_bytes());
        out.extend_from_slice(&44u64.to_le_bytes()); // remaining size
        out.extend_from_slice(&45u16.to_le_bytes()); // version made by
        out.extend_from_slice(&45u16.to_le_bytes()); // version needed
        out.extend_from_slice(&u32::from(disk_number).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes()); // cd start disk
        out.extend_from_slice(&(entries.len() as u64).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u64).to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());

        // ZIP64 EOCD Locator
        out.extend_from_slice(&ZIP64_LOCATOR_SIG.to_le_bytes());
        out.extend_from_slice(&u32::from(disk_number).to_le_bytes());
        out.extend_from_slice(&zip64_eocd_offset.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes()); // total disks
    }

    let eocd_entries = if use_zip64 {
        u16::MAX
    } else {
        entries.len() as u16
    };
    let eocd_cd_size = if use_zip64 { u32::MAX } else { cd_size as u32 };
    let eocd_cd_offset = if use_zip64 {
        u32::MAX
    } else {
        cd_offset as u32
    };

    out.extend_from_slice(&ZIP_EOCD_SIG.to_le_bytes());
    out.extend_from_slice(&disk_number.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&eocd_entries.to_le_bytes());
    out.extend_from_slice(&eocd_entries.to_le_bytes());
    out.extend_from_slice(&eocd_cd_size.to_le_bytes());
    out.extend_from_slice(&eocd_cd_offset.to_le_bytes());
    out.extend_from_slice(&(comment.len() as u16).to_le_bytes());
    out.extend_from_slice(comment);
    out
}

#[test]
fn load_zip_preview_reads_sorted_entries_utf8_lossy_and_encryption() {
    let dir = TestDir::new("preview-zip-valid");
    let zip_path = dir.join("bundle.zip");
    let bytes = build_synthetic_zip(
        &[
            SyntheticZipEntry {
                flags: 0x0801, // UTF-8 + encrypted
                ..SyntheticZipEntry::file(b"src/main.rs", 512, 2_048)
            },
            SyntheticZipEntry::dir(b"docs/"),
            SyntheticZipEntry::file("ドキュメント/議事録.md".as_bytes(), 100, 100),
            SyntheticZipEntry {
                flags: 0,
                version_made_by: 0,
                external_attrs: 0,
                ..SyntheticZipEntry::file(b"legacy/\x82\xa0.txt", 40, 80)
            },
        ],
        false,
        0,
        b"archive comment",
    );
    fs::write(&zip_path, bytes).expect("write zip");

    let outcome = load_preview(&zip_path, EntryKind::File, None, SystemTime::now());
    assert_eq!(outcome.kind_label, "ZIP archive");
    match outcome.payload {
        PreviewPayload::Archive(archive) => {
            assert_eq!(archive.total_entries, 4);
            assert_eq!(archive.entries.len(), 4);
            assert_eq!(archive.total_uncompressed, 2_228);
            assert_eq!(archive.total_compressed, 652);
            assert!(archive.has_encrypted);
            assert!(!archive.truncated);

            // Sorted ASCII case-insensitively
            assert_eq!(archive.entries[0].path, "docs/");
            assert!(archive.entries[0].is_dir);
            assert_eq!(archive.entries[1].path, "legacy/\u{FFFD}\u{FFFD}.txt");
            assert!(!archive.entries[1].is_dir);
            assert_eq!(archive.entries[2].path, "src/main.rs");
            assert!(archive.entries[2].encrypted);
            assert_eq!(archive.entries[3].path, "ドキュメント/議事録.md");
        }
        other => panic!("expected Archive preview, got {other:?}"),
    }
}

#[test]
fn load_zip_preview_handles_empty_zip_and_zip64_sizes() {
    let dir = TestDir::new("preview-zip-empty-z64");

    // 1. Empty ZIP
    let empty_path = dir.join("empty.zip");
    fs::write(&empty_path, build_synthetic_zip(&[], false, 0, b"")).expect("write empty zip");
    let empty_outcome = load_preview(&empty_path, EntryKind::File, None, SystemTime::now());
    match empty_outcome.payload {
        PreviewPayload::Archive(archive) => {
            assert!(archive.entries.is_empty());
            assert_eq!(archive.total_entries, 0);
            assert!(!archive.truncated);
            assert!(!archive.has_encrypted);
        }
        other => panic!("expected empty Archive preview, got {other:?}"),
    }

    // 2. ZIP64 with >4 GiB file sizes
    let z64_path = dir.join("huge.zip");
    let big_uncomp = 5_u64 * 1024 * 1024 * 1024;
    let big_comp = 4_500_000_000_u64;
    let z64_bytes = build_synthetic_zip(
        &[SyntheticZipEntry {
            force_zip64_extra: true,
            ..SyntheticZipEntry::file(b"backup.img", big_comp, big_uncomp)
        }],
        true,
        0,
        b"",
    );
    fs::write(&z64_path, z64_bytes).expect("write zip64");
    let z64_outcome = load_preview(&z64_path, EntryKind::File, None, SystemTime::now());
    match z64_outcome.payload {
        PreviewPayload::Archive(archive) => {
            assert_eq!(archive.total_entries, 1);
            assert_eq!(archive.entries[0].path, "backup.img");
            assert_eq!(archive.entries[0].uncompressed_size, big_uncomp);
            assert_eq!(archive.entries[0].compressed_size, big_comp);
            assert_eq!(archive.total_uncompressed, big_uncomp);
            assert_eq!(archive.total_compressed, big_comp);
        }
        other => panic!("expected ZIP64 Archive preview, got {other:?}"),
    }
}

#[test]
fn load_zip_preview_enforces_entry_cap_and_cd_byte_cap() {
    let dir = TestDir::new("preview-zip-caps");

    let names: Vec<String> = (0..12).map(|i| format!("item-{i:02}.txt")).collect();
    let specs: Vec<SyntheticZipEntry<'_>> = names
        .iter()
        .map(|name| SyntheticZipEntry::file(name.as_bytes(), 10, 20))
        .collect();

    let zip_path = dir.join("many.zip");
    fs::write(&zip_path, build_synthetic_zip(&specs, false, 0, b"")).expect("write zip");

    // Entry cap truncation
    let mut file = File::open(&zip_path).expect("open zip");
    let entry_capped = read_zip_central_directory_with_limits(&mut file, 5, ARCHIVE_CD_MAX_BYTES)
        .expect("entry-capped read");
    assert!(entry_capped.truncated);
    assert_eq!(entry_capped.entries.len(), 5);
    assert_eq!(entry_capped.total_entries, 12);
    assert_eq!(entry_capped.total_uncompressed, 240);

    // Central Directory byte cap truncation (each header is 46 + 11 = 57 bytes -> cap at 130 yields 2 entries)
    let cd_capped =
        read_zip_central_directory_with_limits(&mut file, ARCHIVE_PREVIEW_MAX_ENTRIES, 130)
            .expect("cd-capped read");
    assert!(cd_capped.truncated);
    assert_eq!(cd_capped.entries.len(), 2);
    assert_eq!(cd_capped.total_entries, 12);
}

#[test]
fn load_zip_preview_falls_back_to_metadata_on_corrupt_non_zip_or_multidisk() {
    let dir = TestDir::new("preview-zip-fallback");

    // 1. Non-ZIP bytes with .zip extension
    let fake_zip = dir.join("not-a-zip.zip");
    fs::write(&fake_zip, b"hello plain bytes not a zip").expect("write fake zip");
    let fake_outcome = load_preview(&fake_zip, EntryKind::File, None, SystemTime::now());
    match fake_outcome.payload {
        PreviewPayload::Metadata(meta) => {
            assert_eq!(meta.kind_label, "ZIP archive");
            assert!(
                meta.note
                    .as_deref()
                    .is_some_and(|n| n.contains("Unable to inspect ZIP archive"))
            );
        }
        other => panic!("expected Metadata fallback for non-zip, got {other:?}"),
    }

    // 2. Truncated ZIP (valid EOCD pointing to truncated Central Directory)
    let mut truncated_bytes =
        build_synthetic_zip(&[SyntheticZipEntry::file(b"a.txt", 5, 10)], false, 0, b"");
    // Corrupt CD header signature at the non-zero Central Directory offset
    truncated_bytes[DUMMY_LOCAL_HEADER.len()] = 0x00;
    let corrupt_zip = dir.join("corrupt.zip");
    fs::write(&corrupt_zip, truncated_bytes).expect("write corrupt zip");
    let corrupt_outcome = load_preview(&corrupt_zip, EntryKind::File, None, SystemTime::now());
    assert!(matches!(
        corrupt_outcome.payload,
        PreviewPayload::Metadata(_)
    ));

    // 3. Multi-disk ZIP archive
    let multidisk_zip = dir.join("split.zip");
    let multidisk_bytes = build_synthetic_zip(
        &[SyntheticZipEntry::file(b"part.bin", 10, 20)],
        false,
        1, // non-zero disk number
        b"",
    );
    fs::write(&multidisk_zip, multidisk_bytes).expect("write multidisk zip");
    let md_outcome = load_preview(&multidisk_zip, EntryKind::File, None, SystemTime::now());
    match md_outcome.payload {
        PreviewPayload::Metadata(meta) => {
            assert!(
                meta.note
                    .as_deref()
                    .is_some_and(|n| n.contains("Multi-disk")),
                "unexpected multi-disk note: {:?}",
                meta.note
            );
        }
        other => panic!("expected Metadata fallback for multi-disk zip, got {other:?}"),
    }
}

#[test]
fn load_markdown_preview_resolves_bounded_local_images_and_respects_text_limits() {
    let dir = TestDir::new("preview-markdown");
    let img_dir = dir.join("assets");
    fs::create_dir_all(&img_dir).expect("create assets");

    // Create 18 distinct local PNG files + 1 spaced filename for percent-decoding + 1 file:// URL target
    for idx in 0..18 {
        fs::write(img_dir.join(format!("pic-{idx:02}.png")), b"stub").expect("write png");
    }
    let spaced = img_dir.join("my photo.png");
    fs::write(&spaced, b"stub").expect("write spaced png");
    let abs_img = img_dir.join("abs.jpg");
    fs::write(&abs_img, b"stub").expect("write abs jpg");

    // 1. Local relative, percent-encoded, absolute, file://, duplicate, remote, missing, and >16 cap
    let mut md = String::from("# Title\n\n");
    md.push_str("![remote](https://example.com/banner.png)\n\n");
    md.push_str("![missing](./assets/does-not-exist.png)\n\n");
    md.push_str("![non-image](./assets/notes.txt)\n\n");
    md.push_str("![spaced](assets/my%20photo.png)\n\n");
    md.push_str("![dup](assets/my%20photo.png)\n\n");
    md.push_str(&format!("![abs]({})\n\n", abs_img.display()));
    md.push_str(&format!(
        "![file-url](file://{})\n\n",
        spaced.display().to_string().replace(' ', "%20")
    ));
    for idx in 0..18 {
        md.push_str(&format!("![p{idx}](./assets/pic-{idx:02}.png)\n\n"));
    }

    let md_path = dir.join("README.md");
    fs::write(&md_path, &md).expect("write markdown");

    let outcome = load_preview(&md_path, EntryKind::File, None, SystemTime::now());
    assert_eq!(outcome.kind_label, "Markdown document");
    match outcome.payload {
        PreviewPayload::Markdown(loaded) => {
            assert!(!loaded.truncated);
            assert_eq!(loaded.local_images.len(), MARKDOWN_MAX_LOCAL_IMAGES);
            assert_eq!(loaded.local_images[0].raw_src, "assets/my%20photo.png");
            assert_eq!(loaded.local_images[0].resolved_path, spaced);
            assert_eq!(loaded.local_images[1].resolved_path, abs_img);
            assert!(
                loaded
                    .local_images
                    .iter()
                    .all(|img| !img.raw_src.starts_with("https://")),
                "remote URLs must never be resolved as local images"
            );
        }
        other => panic!("expected Markdown preview, got {other:?}"),
    }

    // 2. Large Markdown >256 KiB is cleanly capped on UTF-8 boundary
    let mut huge = String::with_capacity(TEXT_PREVIEW_MAX_BYTES + 64);
    huge.push_str("# ");
    while huge.len() < TEXT_PREVIEW_MAX_BYTES + 30 {
        huge.push('あ');
    }
    let huge_path = dir.join("large.md");
    fs::write(&huge_path, huge.as_bytes()).expect("write large md");
    let huge_outcome = load_preview(&huge_path, EntryKind::File, None, SystemTime::now());
    match huge_outcome.payload {
        PreviewPayload::Markdown(loaded) => {
            assert!(loaded.truncated);
            assert!(loaded.shown_bytes <= TEXT_PREVIEW_MAX_BYTES);
            assert_eq!(loaded.total_bytes, huge.len() as u64);
        }
        other => panic!("expected truncated Markdown preview, got {other:?}"),
    }

    // 3. Binary file disguised with .md extension falls back to Metadata("Binary file")
    let bin_md = dir.join("corrupt.md");
    fs::write(&bin_md, b"\x00\x01\x02not markdown").expect("write binary md");
    let bin_outcome = load_preview(&bin_md, EntryKind::File, None, SystemTime::now());
    match bin_outcome.payload {
        PreviewPayload::Metadata(meta) => {
            assert_eq!(meta.kind_label, "Binary file");
        }
        other => panic!("expected Metadata fallback for binary .md, got {other:?}"),
    }
}

#[test]
fn load_pdf_preview_renders_pages_and_falls_back_on_oversized_or_invalid_inputs() {
    let dir = TestDir::new("preview-pdf");

    // 1. Valid 2-page PDF opens off-thread, rasterizes page 0, and supports page 1 rasterization
    let pdf_path = dir.join("guide.pdf");
    let pdf_bytes = build_test_pdf(2);
    fs::write(&pdf_path, &pdf_bytes).expect("write valid pdf");

    let outcome = load_preview(&pdf_path, EntryKind::File, None, SystemTime::now());
    assert_eq!(outcome.kind_label, "PDF document");
    assert_eq!(outcome.file_size, Some(pdf_bytes.len() as u64));

    match outcome.payload {
        PreviewPayload::Pdf(loaded) => {
            assert_eq!(loaded.page_count, 2);
            assert_eq!(loaded.page_index, 0);
            // Page 0 is portrait 200x300 -> height is longer edge (1920), width < height
            assert_eq!(loaded.page_image.height, PDF_PREVIEW_MAX_EDGE_PX);
            assert!(loaded.page_image.width < loaded.page_image.height);
            assert_eq!(
                loaded.page_image.rgba.len(),
                (loaded.page_image.width as usize) * (loaded.page_image.height as usize) * 4
            );

            // Page 1 is landscape 300x200 -> width is longer edge (1920), width > height
            let page1 = rasterize_pdf_page(pdf_path.clone(), &loaded.doc, 1);
            assert_eq!(page1.page_index, 1);
            let img1 = page1.result.expect("page 1 rasterization");
            assert_eq!(img1.width, PDF_PREVIEW_MAX_EDGE_PX);
            assert!(img1.width > img1.height);
        }
        other => panic!("expected Pdf payload for valid PDF, got {other:?}"),
    }

    // 2. Oversized PDF pre-check falls back to metadata without reading full file
    let oversized =
        load_pdf_preview_with_limit(&pdf_path, "PDF document", None, SystemTime::now(), 32);
    match oversized.payload {
        PreviewPayload::Metadata(meta) => {
            assert_eq!(meta.kind_label, "PDF document");
            assert!(
                meta.note
                    .as_deref()
                    .is_some_and(|n| n.contains("exceeds") && n.contains("limit")),
                "unexpected oversized note: {:?}",
                meta.note
            );
        }
        other => panic!("expected Metadata fallback for oversized PDF, got {other:?}"),
    }

    // 3. Corrupt / non-PDF file falls back to metadata cleanly
    let bad_pdf = dir.join("broken.pdf");
    fs::write(&bad_pdf, b"not a real pdf document").expect("write bad pdf");
    let bad_outcome = load_preview(&bad_pdf, EntryKind::File, None, SystemTime::now());
    match bad_outcome.payload {
        PreviewPayload::Metadata(meta) => {
            assert_eq!(meta.kind_label, "PDF document");
            assert!(
                meta.note.is_some(),
                "corrupt PDF fallback must provide an explanatory note"
            );
        }
        other => panic!("expected Metadata fallback for corrupt PDF, got {other:?}"),
    }
}

#[test]
fn load_mermaid_preview_loads_source_and_falls_back_on_binary() {
    let dir = TestDir::new("preview-mermaid");

    let mmd_path = dir.join("arch.mmd");
    fs::write(&mmd_path, "flowchart LR\n  A[Start] --> B[End]\n").expect("write mmd");
    match load_preview(&mmd_path, EntryKind::File, None, SystemTime::now()).payload {
        PreviewPayload::Mermaid(loaded) => {
            assert!(!loaded.truncated);
            assert!(loaded.source.contains("flowchart LR"));
        }
        other => panic!("expected Mermaid payload, got {other:?}"),
    }

    let bin_mmd = dir.join("bad.mmd");
    fs::write(&bin_mmd, b"\x00\x01binary").expect("write bin mmd");
    assert!(matches!(
        load_preview(&bin_mmd, EntryKind::File, None, SystemTime::now()).payload,
        PreviewPayload::Metadata(_)
    ));
}

#[test]
fn load_diff_preview_parses_unified_diff_and_falls_back_for_plain_patch() {
    let dir = TestDir::new("preview-diff");
    let sample_diff = concat!(
        "diff --git a/src/lib.rs b/src/lib.rs\n",
        "--- a/src/lib.rs\n",
        "+++ b/src/lib.rs\n",
        "@@ -1,3 +1,4 @@\n",
        " fn main() {\n",
        "-    println!(\"old\");\n",
        "+    println!(\"new\");\n",
        "+    println!(\"more\");\n",
        " }\n",
    );
    let diff_path = dir.join("change.diff");
    fs::write(&diff_path, sample_diff).expect("write diff");
    match load_preview(&diff_path, EntryKind::File, None, SystemTime::now()).payload {
        PreviewPayload::Diff(loaded) => {
            assert_eq!(loaded.file_count, 1);
            assert_eq!(loaded.additions, 2);
            assert_eq!(loaded.deletions, 1);
            assert!(!loaded.truncated);
        }
        other => panic!("expected Diff payload, got {other:?}"),
    }

    let non_diff = dir.join("notes.patch");
    fs::write(&non_diff, "just plain notes, not a unified diff\n").expect("write non-diff");
    assert!(
        matches!(
            load_preview(&non_diff, EntryKind::File, None, SystemTime::now()).payload,
            PreviewPayload::Text(_)
        ),
        "empty/non-diff .patch should fall back to syntax-highlighted text"
    );
}

#[test]
fn load_ansi_log_preview_auto_detects_escapes_and_keeps_plain_logs_on_text() {
    let dir = TestDir::new("preview-ansi");

    let ansi_log = dir.join("cargo-test.log");
    fs::write(
        &ansi_log,
        "\x1b[1;32mPASS\x1b[0m preview::tests\n\x1b[31mFAIL\x1b[0m sample\n",
    )
    .expect("write ansi log");
    let ansi_outcome = load_preview(&ansi_log, EntryKind::File, None, SystemTime::now());
    assert_eq!(ansi_outcome.kind_label, "ANSI log");
    match ansi_outcome.payload {
        PreviewPayload::AnsiLog(loaded) => {
            assert!(!loaded.truncated);
            assert_eq!(loaded.log.line_count(), 2);
            assert_eq!(
                loaded.log.plain_text(),
                "PASS preview::tests\nFAIL sample\n"
            );
        }
        other => panic!("expected AnsiLog payload for ANSI .log, got {other:?}"),
    }

    let plain_log = dir.join("plain.log");
    fs::write(&plain_log, "2026-12-20 INFO started cleanly\n").expect("write plain log");
    let plain_outcome = load_preview(&plain_log, EntryKind::File, None, SystemTime::now());
    assert_eq!(plain_outcome.kind_label, "Plain text");
    assert!(
        matches!(plain_outcome.payload, PreviewPayload::Text(_)),
        "plain .log without ANSI escapes must stay on lightweight Text preview"
    );

    let explicit_ansi = dir.join("out.ansi");
    fs::write(&explicit_ansi, "\x1b[32mok\x1b[0m\n").expect("write explicit ansi");
    assert!(matches!(
        load_preview(&explicit_ansi, EntryKind::File, None, SystemTime::now()).payload,
        PreviewPayload::AnsiLog(_)
    ));
}

#[test]
fn classifies_native_media_extensions_and_keeps_unsupported_containers_on_metadata() {
    for (file, expected_label) in [
        ("clip.mp4", "MP4 video"),
        ("CLIP.MP4", "MP4 video"),
        ("capture.mov", "QuickTime movie"),
        ("movie.M4V", "M4V video"),
    ] {
        let kind = classify_path(Path::new(file), EntryKind::File);
        assert_eq!(
            kind,
            PreviewKind::Video {
                kind_label: expected_label
            },
            "expected Video for {file}"
        );
    }

    for (file, expected_label) in [
        ("song.mp3", "MP3 audio"),
        ("TRACK.M4A", "MPEG-4 audio"),
        ("sample.wav", "WAV audio"),
        ("voice.aac", "AAC audio"),
        ("clip.aif", "AIFF audio"),
        ("master.AIFF", "AIFF audio"),
        ("lossless.flac", "FLAC audio"),
        ("ringtone.caf", "Core Audio"),
    ] {
        let kind = classify_path(Path::new(file), EntryKind::File);
        assert_eq!(
            kind,
            PreviewKind::Audio {
                kind_label: expected_label
            },
            "expected Audio for {file}"
        );
    }

    for file in [
        "movie.mkv",
        "clip.avi",
        "web.webm",
        "video.ogv",
        "audio.ogg",
        "voice.oga",
        "stream.opus",
    ] {
        assert!(
            matches!(
                classify_path(Path::new(file), EntryKind::File),
                PreviewKind::Metadata { .. }
            ),
            "unsupported container {file} must remain on Metadata fallback"
        );
    }
}

#[test]
fn formats_media_duration_and_subtitles() {
    assert_eq!(format_media_duration(0.0), "0:00");
    assert_eq!(format_media_duration(-4.0), "0:00");
    assert_eq!(format_media_duration(f64::NAN), "0:00");
    assert_eq!(format_media_duration(5.9), "0:05");
    assert_eq!(format_media_duration(65.0), "1:05");
    assert_eq!(format_media_duration(3_665.2), "1:01:05");

    let meta = MetadataPreview {
        kind_label: "MP4 video".to_owned(),
        size_label: "4.2 MB".to_owned(),
        packed_label: None,
        dir_size: DirSizeDisplay::None,
        modified_label: "1m ago".to_owned(),
        permissions_label: "rw-r--r-- (0644)".to_owned(),
        item_count_label: None,
        display_path: "~/Movies/demo.mp4".to_owned(),
        note: None,
        thumbnail_eligible: false,
        thumbnail: None,
    };
    let video_entry = DirEntry::from_parts(
        "demo.mp4".to_owned(),
        PathBuf::from("/tmp/demo.mp4"),
        EntryKind::File,
        Some(4_200_000),
        "1m ago".to_owned(),
    );
    let video_preview = PreviewState::ready(
        PaneSide::Right,
        &video_entry,
        "MP4 video",
        PreviewContent::Media(Box::new(MediaPreview::ready_scene(
            MediaKind::Video,
            None,
            None,
            Some(94.0),
            Some((1920, 1080)),
            true,
            meta.clone(),
        ))),
    );
    assert_eq!(
        video_preview.subtitle(),
        "4.2 MB • MP4 video • 1920 × 1080 • 1:34"
    );

    let audio_entry = DirEntry::from_parts(
        "track.wav".to_owned(),
        PathBuf::from("/tmp/track.wav"),
        EntryKind::File,
        Some(32_044),
        "1m ago".to_owned(),
    );
    let audio_preview = PreviewState::ready(
        PaneSide::Right,
        &audio_entry,
        "WAV audio",
        PreviewContent::Media(Box::new(MediaPreview::ready_scene(
            MediaKind::Audio,
            None,
            None,
            Some(222.0),
            None,
            true,
            meta,
        ))),
    );
    assert_eq!(audio_preview.subtitle(), "32.0 KB • WAV audio • 3:42");
}

#[test]
fn loads_valid_wav_off_thread_and_falls_back_on_corrupt_media() {
    let dir = TestDir::new("preview-media");

    // 1. Valid 2-second 8 kHz mono PCM WAV probed by AVFoundation.
    let wav_path = dir.join("tone.wav");
    fs::write(&wav_path, synth_pcm_wav_bytes(8_000, 16_000)).expect("write wav");
    let wav_outcome = load_preview(&wav_path, EntryKind::File, None, SystemTime::now());
    assert_eq!(wav_outcome.kind_label, "WAV audio");
    match wav_outcome.payload {
        PreviewPayload::Media(loaded) => {
            assert_eq!(loaded.kind, MediaKind::Audio);
            assert!(loaded.has_sound);
            assert_eq!(loaded.natural_size, None);
            let dur = loaded.duration.expect("probed WAV duration");
            assert!((dur - 2.0).abs() < 0.1, "expected ~2.0s WAV, got {dur}");
        }
        other => panic!("expected Media payload for valid WAV, got {other:?}"),
    }

    // 2. Corrupt MP4 falls back cleanly to Metadata with error note.
    let bad_mp4 = dir.join("corrupt.mp4");
    fs::write(&bad_mp4, b"not a valid mp4 container").expect("write bad mp4");
    match load_preview(&bad_mp4, EntryKind::File, None, SystemTime::now()).payload {
        PreviewPayload::Metadata(meta) => {
            assert!(
                meta.note.is_some(),
                "expected error note on corrupt MP4, got {:?}",
                meta.note
            );
        }
        other => panic!("expected Metadata fallback for corrupt MP4, got {other:?}"),
    }

    // 3. Empty MP3 falls back cleanly to Metadata with error note.
    let empty_mp3 = dir.join("empty.mp3");
    fs::write(&empty_mp3, b"").expect("write empty mp3");
    match load_preview(&empty_mp3, EntryKind::File, None, SystemTime::now()).payload {
        PreviewPayload::Metadata(meta) => {
            assert!(meta.note.is_some(), "expected fallback note on empty MP3");
        }
        other => panic!("expected Metadata fallback for empty MP3, got {other:?}"),
    }
}

#[test]
fn dir_size_display_formats_calculating_ready_partial_and_subtitle() {
    use crate::dir_size::DirSizeResult;

    assert_eq!(DirSizeDisplay::None.format_row_label(), None);
    assert_eq!(DirSizeDisplay::None.partial_note(), None);

    assert_eq!(
        DirSizeDisplay::Calculating {
            bytes_so_far: 0,
            files_so_far: 0,
        }
        .format_row_label()
        .as_deref(),
        Some("Calculating…")
    );
    assert_eq!(
        DirSizeDisplay::Calculating {
            bytes_so_far: 1_400_000,
            files_so_far: 1_234,
        }
        .format_row_label()
        .as_deref(),
        Some("Calculating… (1.4 MB, 1,234 files)")
    );

    let exact = DirSizeDisplay::Ready(DirSizeResult {
        bytes: 4_800_000,
        file_count: 1,
        skipped_dirs: 0,
    });
    assert_eq!(
        exact.format_row_label().as_deref(),
        Some("4.8 MB (4,800,000 bytes • 1 file)")
    );
    assert_eq!(exact.partial_note(), None);

    let partial = DirSizeDisplay::Ready(DirSizeResult {
        bytes: 1_200_000_000,
        file_count: 4_321,
        skipped_dirs: 2,
    });
    assert_eq!(
        partial.format_row_label().as_deref(),
        Some("~1.2 GB (1,200,000,000 bytes • 4,321 files)")
    );
    assert_eq!(
        partial.partial_note().as_deref(),
        Some("2 unreadable folders skipped")
    );

    let dir_entry = DirEntry::from_parts(
        "src".to_owned(),
        PathBuf::from("/tmp/src"),
        EntryKind::Directory,
        None,
        "2m ago".to_owned(),
    );
    let meta = MetadataPreview {
        kind_label: "Folder".to_owned(),
        size_label: "--".to_owned(),
        packed_label: None,
        dir_size: partial,
        modified_label: "2m ago".to_owned(),
        permissions_label: "rwxr-xr-x (0755)".to_owned(),
        item_count_label: Some("12 items".to_owned()),
        display_path: "~/src".to_owned(),
        note: None,
        thumbnail_eligible: false,
        thumbnail: None,
    };
    let preview = PreviewState::ready(
        PaneSide::Right,
        &dir_entry,
        "Folder",
        PreviewContent::Metadata(meta),
    );
    assert_eq!(preview.subtitle(), "~1.2 GB • Folder");
}

#[test]
fn classify_path_recognizes_office_iwork_design_raw_3d_and_thumbnail_skip_list() {
    for (path, expected_label) in [
        ("/docs/spec.doc", "Word document"),
        ("/docs/Spec.DOCX", "Word document"),
        ("/docs/budget.xls", "Excel spreadsheet"),
        ("/docs/budget.xlsx", "Excel spreadsheet"),
        ("/docs/deck.ppt", "PowerPoint presentation"),
        ("/docs/deck.pptx", "PowerPoint presentation"),
        ("/docs/letter.pages", "Pages document"),
        ("/docs/sheet.numbers", "Numbers spreadsheet"),
        ("/docs/talk.key", "Keynote presentation"),
        ("/docs/report.odt", "OpenDocument file"),
        ("/docs/calc.ods", "OpenDocument file"),
        ("/docs/slides.odp", "OpenDocument file"),
        ("/docs/notes.rtf", "Rich Text document"),
        ("/docs/book.epub", "EPUB e-book"),
        ("/photos/shot.HEIC", "HEIF image"),
        ("/photos/shot.heif", "HEIF image"),
        ("/photos/banner.avif", "AVIF image"),
        ("/photos/scan.tif", "TIFF image"),
        ("/photos/scan.TIFF", "TIFF image"),
        ("/design/mockup.psd", "Photoshop document"),
        ("/design/logo.ai", "Illustrator document"),
        ("/design/print.eps", "EPS document"),
        ("/photos/raw.dng", "RAW image"),
        ("/photos/raw.cr2", "RAW image"),
        ("/photos/raw.cr3", "RAW image"),
        ("/photos/raw.nef", "RAW image"),
        ("/photos/raw.arw", "RAW image"),
        ("/photos/raw.raf", "RAW image"),
        ("/photos/raw.orf", "RAW image"),
        ("/photos/raw.rw2", "RAW image"),
        ("/models/chair.usdz", "USDZ 3D model"),
        ("/models/mesh.obj", "3D model"),
        ("/fonts/Inter.otf", "Font file"),
    ] {
        assert_eq!(
            classify_path(Path::new(path), EntryKind::File),
            PreviewKind::Metadata {
                kind_label: expected_label,
            },
            "unexpected classification for {path}"
        );
        assert!(
            !is_thumbnail_skipped(Path::new(path)),
            "{path} should be eligible for Quick Look thumbnails"
        );
    }

    for skipped in [
        "/work/.DS_Store",
        "/work/.ds_store",
        "/build/app.o",
        "/build/libfoo.a",
        "/build/libfoo.dylib",
        "/build/libfoo.so",
        "/build/mod.wasm",
        "/build/tool.exe",
        "/build/tool.dll",
        "/build/blob.bin",
        "/build/Main.class",
        "/build/app.jar",
        "/downloads/zeropane.dmg",
        "/downloads/installer.PKG",
        "/data/cache.sqlite",
        "/data/cache.sqlite3",
        "/data/cache.db",
        "/archives/src.tar",
        "/archives/src.tar.gz",
        "/archives/src.tgz",
        "/archives/src.bz2",
        "/archives/src.xz",
        "/archives/src.zst",
        "/archives/src.7z",
        "/archives/src.rar",
    ] {
        assert!(
            is_thumbnail_skipped(Path::new(skipped)),
            "{skipped} should be in the thumbnail skip-list"
        );
    }
}

#[test]
fn load_preview_sets_thumbnail_eligibility_and_preserves_exclusions_and_fallbacks() {
    let dir = TestDir::new("preview-thumb-eligibility");
    let now = SystemTime::now();

    // 1. Eligible unsupported regular files -> thumbnail_eligible = true, thumbnail = None
    let docx = dir.join("spec.docx");
    fs::write(&docx, b"PK\x03\x04fake-docx").expect("write docx");
    match load_preview(&docx, EntryKind::File, None, now).payload {
        PreviewPayload::Metadata(meta) => {
            assert_eq!(meta.kind_label, "Word document");
            assert!(meta.thumbnail_eligible);
            assert!(meta.thumbnail.is_none());
        }
        other => panic!("expected Metadata for .docx, got {other:?}"),
    }

    // 2. Unknown extension containing binary bytes -> binary fallback with thumbnail_eligible = true
    let custom_bin = dir.join("drawing.sketch");
    fs::write(&custom_bin, b"\x00\x01\x02\x03sketch-binary").expect("write unknown binary");
    match load_preview(&custom_bin, EntryKind::File, None, now).payload {
        PreviewPayload::Metadata(meta) => {
            assert_eq!(meta.kind_label, "Binary file");
            assert!(meta.thumbnail_eligible);
            assert!(meta.thumbnail.is_none());
        }
        other => panic!("expected Metadata fallback for unknown binary, got {other:?}"),
    }

    // 3. Skip-listed regular files -> thumbnail_eligible = false
    for name in [".DS_Store", "installer.dmg", "lib.o", "archive.tar.gz"] {
        let p = dir.join(name);
        fs::write(&p, b"\x00\x01skip").expect("write skipped file");
        match load_preview(&p, EntryKind::File, None, now).payload {
            PreviewPayload::Metadata(meta) => {
                assert!(
                    !meta.thumbnail_eligible,
                    "{name} must not be thumbnail_eligible"
                );
            }
            other => panic!("expected Metadata for {name}, got {other:?}"),
        }
    }

    // 4. Directories, `..` parent, and `.app` bundles -> thumbnail_eligible = false
    let app = dir.join("Tool.app");
    fs::create_dir(&app).expect("create app dir");
    for (path, kind) in [
        (dir.path(), EntryKind::Directory),
        (dir.path(), EntryKind::Parent),
        (app.as_path(), EntryKind::AppBundle),
    ] {
        match load_preview(path, kind, None, now).payload {
            PreviewPayload::Metadata(meta) => {
                assert!(
                    !meta.thumbnail_eligible,
                    "{kind:?} must never be thumbnail_eligible"
                );
            }
            other => panic!("expected Metadata for {kind:?}, got {other:?}"),
        }
    }

    // 5. Native-preview error fallbacks -> thumbnail_eligible = false and failure notice retained
    let corrupt_zip = dir.join("broken.zip");
    fs::write(&corrupt_zip, b"not a zip file").expect("write broken zip");
    match load_preview(&corrupt_zip, EntryKind::File, None, now).payload {
        PreviewPayload::Metadata(meta) => {
            assert!(!meta.thumbnail_eligible);
            assert!(
                meta.note
                    .as_deref()
                    .is_some_and(|n| n.contains("Unable to inspect ZIP"))
            );
        }
        other => panic!("expected Metadata fallback for broken zip, got {other:?}"),
    }

    let corrupt_pdf = dir.join("broken.pdf");
    fs::write(&corrupt_pdf, b"not a pdf").expect("write broken pdf");
    match load_preview(&corrupt_pdf, EntryKind::File, None, now).payload {
        PreviewPayload::Metadata(meta) => {
            assert!(!meta.thumbnail_eligible);
            assert!(meta.note.is_some());
        }
        other => panic!("expected Metadata fallback for broken pdf, got {other:?}"),
    }

    let corrupt_wav = dir.join("broken.wav");
    fs::write(&corrupt_wav, b"not a wav").expect("write broken wav");
    match load_preview(&corrupt_wav, EntryKind::File, None, now).payload {
        PreviewPayload::Metadata(meta) => {
            assert!(!meta.thumbnail_eligible);
            assert!(
                meta.note
                    .as_deref()
                    .is_some_and(|n| n.contains("Unable to preview media"))
            );
        }
        other => panic!("expected Metadata fallback for broken wav, got {other:?}"),
    }

    // Binary content inside a known code/markdown extension stays a native fallback (ineligible)
    let corrupt_rs = dir.join("corrupt.rs");
    fs::write(&corrupt_rs, b"\x00\x01\x02not-rust").expect("write corrupt rs");
    match load_preview(&corrupt_rs, EntryKind::File, None, now).payload {
        PreviewPayload::Metadata(meta) => {
            assert!(
                !meta.thumbnail_eligible,
                "binary fallback for native code file must not trigger QL thumbnail"
            );
        }
        other => panic!("expected Metadata fallback for corrupt .rs, got {other:?}"),
    }
}

#[test]
fn remote_metadata_preview_populates_structured_fields_without_io_or_thumbnails() {
    let target = crate::location::SshTarget::new("prod-web");
    let file_entry = DirEntry::from_parts(
        "nginx.conf".to_owned(),
        crate::location::Location::ssh(target.clone(), "/etc/nginx/nginx.conf"),
        EntryKind::File,
        Some(2_048),
        "3m ago".to_owned(),
    )
    .with_mode(Some(0o100_644));
    let preview = PreviewState::remote_metadata(PaneSide::Right, &file_entry, 1);
    assert_eq!(preview.entry_name, "nginx.conf");
    assert_eq!(preview.file_size, Some(2_048));
    match preview.content {
        PreviewContent::Metadata(meta) => {
            assert_eq!(meta.display_path, "ssh://prod-web/etc/nginx/nginx.conf");
            assert_eq!(meta.permissions_label, "rw-r--r-- (0644)");
            assert_eq!(meta.modified_label, "3m ago");
            assert_eq!(meta.dir_size, DirSizeDisplay::None);
            assert!(!meta.thumbnail_eligible);
            assert!(meta.thumbnail.is_none());
            assert!(
                meta.note
                    .as_deref()
                    .is_some_and(|n| n.contains("metadata-only"))
            );
        }
        other => panic!("expected Metadata preview for remote file, got {other:?}"),
    }

    let link_entry = DirEntry::from_parts(
        "current".to_owned(),
        crate::location::Location::ssh(target, "/srv/current"),
        EntryKind::File,
        None,
        "1h ago".to_owned(),
    )
    .with_symlink(true);
    let link_preview = PreviewState::remote_metadata(PaneSide::Right, &link_entry, 2);
    assert_eq!(link_preview.kind_label, "Remote Symbolic Link");
}

#[test]
fn load_remote_preview_handles_text_rich_truncation_binary_images_caps_and_zero_download_metadata()
{
    use crate::location::{Location, RemotePath, SshTarget};
    use crate::remote_ops::test_virtual_fs::VirtualRemoteFs;

    let vfs = VirtualRemoteFs::new();
    let host = SshTarget::new("prod-web");
    vfs.add_host(host.clone(), "/home/deploy");

    let mk_entry = |name: &str, kind: EntryKind, size: Option<u64>, is_symlink: bool| {
        DirEntry::from_parts(
            name.to_owned(),
            Location::ssh(host.clone(), format!("/srv/{name}")),
            kind,
            size,
            "1m ago".to_owned(),
        )
        .with_mode(Some(0o100_644))
        .with_symlink(is_symlink)
    };

    // 1. Oversized Rust code (> 256 KiB) truncates at TEXT_PREVIEW_MAX_BYTES cleanly.
    let big_rs: Vec<u8> = "fn main() {}\n"
        .repeat((TEXT_PREVIEW_MAX_BYTES / 13) + 100)
        .into_bytes();
    let rs_path = RemotePath::new(host.clone(), "/srv/main.rs");
    vfs.put_file(&rs_path, &big_rs, 0o644, Some(1_700_000_000));
    let rs_entry = mk_entry("main.rs", EntryKind::File, Some(big_rs.len() as u64), false);
    assert!(is_remote_preview_fetchable(&rs_entry));
    let rs_out = load_remote_preview(&vfs, &rs_entry, &|| false).expect("rs outcome");
    assert_eq!(rs_out.path, rs_entry.path);
    match rs_out.payload {
        PreviewPayload::Text(txt) => {
            assert!(txt.truncated);
            assert_eq!(txt.shown_bytes, TEXT_PREVIEW_MAX_BYTES);
            assert_eq!(txt.total_bytes, big_rs.len() as u64);
        }
        other => panic!("expected truncated Text payload, got {other:?}"),
    }

    // 2. Remote Markdown renders with ZERO extra SFTP requests for relative images.
    let md_path = RemotePath::new(host.clone(), "/srv/README.md");
    vfs.put_file(
        &md_path,
        b"# Deploy\n\n![arch](./diagram.png)\n",
        0o644,
        Some(1_700_000_000),
    );
    let md_entry = mk_entry("README.md", EntryKind::File, Some(32), false);
    let calls_before_md = vfs.prefix_read_calls().len();
    let md_out = load_remote_preview(&vfs, &md_entry, &|| false).expect("md outcome");
    assert_eq!(
        vfs.prefix_read_calls().len(),
        calls_before_md + 1,
        "remote Markdown must fetch only the .md file itself"
    );
    match md_out.payload {
        PreviewPayload::Markdown(md) => {
            assert!(md.local_images.is_empty());
            assert!(!md.truncated);
        }
        other => panic!("expected Markdown payload, got {other:?}"),
    }

    // 3. Mermaid, Diff, and ANSI log (.log with CSI escapes) parse via shared pure-buffer loaders.
    let mmd_path = RemotePath::new(host.clone(), "/srv/flow.mmd");
    vfs.put_file(&mmd_path, b"graph TD\n  A --> B\n", 0o644, None);
    let mmd_out = load_remote_preview(
        &vfs,
        &mk_entry("flow.mmd", EntryKind::File, Some(19), false),
        &|| false,
    )
    .expect("mmd outcome");
    assert!(matches!(mmd_out.payload, PreviewPayload::Mermaid(_)));

    let diff_path = RemotePath::new(host.clone(), "/srv/fix.diff");
    vfs.put_file(
        &diff_path,
        b"--- a/foo.rs\n+++ b/foo.rs\n@@ -1 +1 @@\n-old\n+new\n",
        0o644,
        None,
    );
    let diff_out = load_remote_preview(
        &vfs,
        &mk_entry("fix.diff", EntryKind::File, Some(50), false),
        &|| false,
    )
    .expect("diff outcome");
    assert!(matches!(diff_out.payload, PreviewPayload::Diff(_)));

    let log_path = RemotePath::new(host.clone(), "/srv/server.log");
    vfs.put_file(&log_path, b"\x1b[32mOK\x1b[0m booted\n", 0o644, None);
    let log_out = load_remote_preview(
        &vfs,
        &mk_entry("server.log", EntryKind::File, Some(20), false),
        &|| false,
    )
    .expect("ansi log outcome");
    assert!(matches!(log_out.payload, PreviewPayload::AnsiLog(_)));
    assert_eq!(log_out.kind_label, "Remote ANSI log");

    // 4. NUL bytes and invalid UTF-8 fall back cleanly to remote binary metadata.
    let nul_path = RemotePath::new(host.clone(), "/srv/data.txt");
    vfs.put_file(&nul_path, b"abc\0def", 0o644, None);
    let nul_out = load_remote_preview(
        &vfs,
        &mk_entry("data.txt", EntryKind::File, Some(7), false),
        &|| false,
    )
    .expect("nul fallback");
    assert!(matches!(
        nul_out.payload,
        PreviewPayload::Metadata(ref meta)
            if !meta.thumbnail_eligible
                && meta.note.as_deref().is_some_and(|n| n.contains("binary"))
    ));

    let bad_utf8_path = RemotePath::new(host.clone(), "/srv/latin1.txt");
    vfs.put_file(&bad_utf8_path, &[0xff, 0xfe, 0x80], 0o644, None);
    let bad_out = load_remote_preview(
        &vfs,
        &mk_entry("latin1.txt", EntryKind::File, Some(3), false),
        &|| false,
    )
    .expect("invalid utf8 fallback");
    assert!(matches!(
        bad_out.payload,
        PreviewPayload::Metadata(ref meta)
            if !meta.thumbnail_eligible
                && meta.note.as_deref().is_some_and(|n| n.contains("UTF-8"))
    ));

    // 5. Image <= 4 MiB returns StartImageBytes in memory; SVG sets `is_svg = true`.
    let png_path = RemotePath::new(host.clone(), "/srv/icon.png");
    vfs.put_file(&png_path, crate::branding::APP_ICON_PNG, 0o644, None);
    let png_entry = mk_entry(
        "icon.png",
        EntryKind::File,
        Some(crate::branding::APP_ICON_PNG.len() as u64),
        false,
    );
    assert!(is_remote_preview_fetchable(&png_entry));
    let png_out = load_remote_preview(&vfs, &png_entry, &|| false).expect("png outcome");
    match png_out.payload {
        PreviewPayload::StartImageBytes {
            bytes,
            is_svg,
            fallback_meta,
        } => {
            assert_eq!(bytes.as_ref(), crate::branding::APP_ICON_PNG);
            assert!(!is_svg);
            assert!(!fallback_meta.thumbnail_eligible);
        }
        other => panic!("expected StartImageBytes for <= 4 MiB png, got {other:?}"),
    }

    let svg_path = RemotePath::new(host.clone(), "/srv/logo.svg");
    let svg_bytes = br##"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8" fill="#0af"/></svg>"##;
    vfs.put_file(&svg_path, svg_bytes, 0o644, None);
    let svg_out = load_remote_preview(
        &vfs,
        &mk_entry(
            "logo.svg",
            EntryKind::File,
            Some(svg_bytes.len() as u64),
            false,
        ),
        &|| false,
    )
    .expect("svg outcome");
    assert!(matches!(
        svg_out.payload,
        PreviewPayload::StartImageBytes { is_svg: true, .. }
    ));

    // 6. Image > 4 MiB: known size skips SFTP completely; unknown size caught by strict cap.
    let huge_size = (REMOTE_IMAGE_PREVIEW_MAX_BYTES as u64) + 1;
    let huge_entry = mk_entry("huge.png", EntryKind::File, Some(huge_size), false);
    assert!(!is_remote_preview_fetchable(&huge_entry));
    assert!(is_remote_oversized_image(&huge_entry));
    let calls_before_huge = vfs.prefix_read_calls().len();
    let huge_out = load_remote_preview(&vfs, &huge_entry, &|| false).expect("oversized outcome");
    assert_eq!(
        vfs.prefix_read_calls().len(),
        calls_before_huge,
        "known >4 MiB remote image must make zero SFTP prefix read calls"
    );
    assert!(matches!(
        huge_out.payload,
        PreviewPayload::Metadata(ref meta)
            if meta.note.as_deref().is_some_and(|n| n.contains("4 MiB"))
    ));

    let unknown_huge_path = RemotePath::new(host.clone(), "/srv/mystery.jpg");
    vfs.put_file(
        &unknown_huge_path,
        &vec![0xFFu8; REMOTE_IMAGE_PREVIEW_MAX_BYTES + 16],
        0o644,
        None,
    );
    let unknown_huge_entry = mk_entry("mystery.jpg", EntryKind::File, None, false);
    let unknown_out =
        load_remote_preview(&vfs, &unknown_huge_entry, &|| false).expect("strict oversized");
    assert!(matches!(
        unknown_out.payload,
        PreviewPayload::Metadata(ref meta)
            if meta.note.as_deref().is_some_and(|n| n.contains("4 MiB"))
    ));

    // 7. Media, PDF, ZIP, directories, and unactivated symlinks stay zero-download metadata.
    let calls_before_zero = vfs.prefix_read_calls().len();
    for entry in [
        mk_entry("clip.mp4", EntryKind::File, Some(1024), false),
        mk_entry("song.mp3", EntryKind::File, Some(1024), false),
        mk_entry("spec.pdf", EntryKind::File, Some(1024), false),
        mk_entry("archive.zip", EntryKind::File, Some(1024), false),
        mk_entry("subdir", EntryKind::Directory, None, false),
        mk_entry("link.rs", EntryKind::File, None, true),
    ] {
        assert!(
            !is_remote_preview_fetchable(&entry),
            "entry: {}",
            entry.name
        );
        let out = load_remote_preview(&vfs, &entry, &|| false).expect("metadata outcome");
        assert!(matches!(out.payload, PreviewPayload::Metadata(_)));
    }
    assert_eq!(
        vfs.prefix_read_calls().len(),
        calls_before_zero,
        "media/PDF/ZIP/dir/symlink must make zero SFTP content downloads"
    );
}

#[test]
fn load_zip_entry_preview_covers_text_rich_images_oversized_and_metadata_fallbacks() {
    use std::sync::Mutex;

    use crate::location::Location;
    use crate::test_support::TestDir;
    use crate::zip_extract::test_helpers::{ZipBuilderEntry, write_real_zip};
    use crate::zip_fs::{ZipIndexCache, load_or_get_archive_index};

    let dir = TestDir::new("preview-zip-content");
    let archive = dir.path().join("bundle.zip");

    let big_rs = "fn main() {}\n"
        .repeat((TEXT_PREVIEW_MAX_BYTES / 13) + 100)
        .into_bytes();
    let svg_bytes = br##"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8" fill="#0af"/></svg>"##;

    let mut encrypted = ZipBuilderEntry::deflated("secret.txt", b"hidden");
    encrypted.flags = 0x0001;

    let mut zstd_entry = ZipBuilderEntry::stored("data.txt", b"not real zstd");
    zstd_entry.method = 93;

    let mut bad_crc = ZipBuilderEntry::deflated("corrupt.rs", b"fn broken() {}");
    bad_crc.crc_override = Some(0xdead_beef);

    let mut huge_img = ZipBuilderEntry::stored("huge.png", b"tiny");
    huge_img.uncompressed_override =
        Some((crate::zip_extract::ZIP_IMAGE_PREVIEW_MAX_BYTES as u32) + 1);

    write_real_zip(
        &archive,
        &[
            ZipBuilderEntry::deflated("main.rs", &big_rs),
            ZipBuilderEntry::deflated("README.md", b"# Archive\n\n![img](./diagram.png)\n"),
            ZipBuilderEntry::deflated("flow.mmd", b"graph TD\n  A --> B\n"),
            ZipBuilderEntry::deflated(
                "fix.diff",
                b"--- a/foo.rs\n+++ b/foo.rs\n@@ -1 +1 @@\n-old\n+new\n",
            ),
            ZipBuilderEntry::deflated("server.log", b"\x1b[32mOK\x1b[0m started\n"),
            ZipBuilderEntry::deflated("bin.txt", b"abc\0def"),
            ZipBuilderEntry::deflated("latin1.txt", &[0xff, 0xfe, 0x80]),
            ZipBuilderEntry::deflated("icon.png", crate::branding::APP_ICON_PNG),
            ZipBuilderEntry::deflated("logo.svg", svg_bytes),
            ZipBuilderEntry::stored("doc.pdf", b"%PDF-1.7"),
            ZipBuilderEntry::stored("clip.mp4", b"mp4"),
            ZipBuilderEntry::stored("song.mp3", b"mp3"),
            ZipBuilderEntry::stored("nested.zip", b"PK\x05\x06"),
            ZipBuilderEntry::dir("subdir/"),
            ZipBuilderEntry::symlink("link.rs", "main.rs"),
            encrypted,
            zstd_entry,
            bad_crc,
            huge_img,
        ],
    );

    let cache = Mutex::new(ZipIndexCache::default());
    let index = load_or_get_archive_index(&cache, &archive).expect("index bundle.zip");

    let mk_entry = |name: &str, kind: EntryKind, is_symlink: bool| {
        let node = index.lookup_node(name);
        DirEntry::from_parts(
            name.to_owned(),
            Location::zip(&archive, name),
            kind,
            node.filter(|n| !n.is_dir).map(|n| n.uncompressed_size),
            "1m ago".to_owned(),
        )
        .with_mode(node.and_then(|n| n.unix_mode))
        .with_symlink(is_symlink)
    };

    // 1. Oversized Rust code (> 256 KiB) truncates at TEXT_PREVIEW_MAX_BYTES with syntax highlighting.
    let rs_entry = mk_entry("main.rs", EntryKind::File, false);
    assert!(is_zip_preview_decompressible(
        &rs_entry,
        index.lookup_node("main.rs")
    ));
    let rs_out = load_zip_entry_preview(&cache, &rs_entry, None, &|| false).expect("rs out");
    match rs_out.payload {
        PreviewPayload::Text(txt) => {
            assert!(txt.truncated);
            assert_eq!(txt.shown_bytes, TEXT_PREVIEW_MAX_BYTES);
            assert_eq!(txt.total_bytes, big_rs.len() as u64);
        }
        other => panic!("expected truncated Text payload, got {other:?}"),
    }

    // 2. Markdown renders with zero local/archive image lookups.
    let md_entry = mk_entry("README.md", EntryKind::File, false);
    let md_out = load_zip_entry_preview(&cache, &md_entry, None, &|| false).expect("md out");
    match md_out.payload {
        PreviewPayload::Markdown(md) => {
            assert!(md.local_images.is_empty());
            assert!(!md.truncated);
        }
        other => panic!("expected Markdown payload, got {other:?}"),
    }

    // 3. Mermaid, Diff, and ANSI log (.log with CSI escapes -> "ANSI log (ZIP)").
    let mmd_out = load_zip_entry_preview(
        &cache,
        &mk_entry("flow.mmd", EntryKind::File, false),
        None,
        &|| false,
    )
    .expect("mmd");
    assert!(matches!(mmd_out.payload, PreviewPayload::Mermaid(_)));

    let diff_out = load_zip_entry_preview(
        &cache,
        &mk_entry("fix.diff", EntryKind::File, false),
        None,
        &|| false,
    )
    .expect("diff");
    assert!(matches!(diff_out.payload, PreviewPayload::Diff(_)));

    let log_out = load_zip_entry_preview(
        &cache,
        &mk_entry("server.log", EntryKind::File, false),
        None,
        &|| false,
    )
    .expect("log");
    assert!(matches!(log_out.payload, PreviewPayload::AnsiLog(_)));
    assert_eq!(log_out.kind_label, "ANSI log (ZIP)");

    // 4. NUL bytes and invalid UTF-8 fall back cleanly to Binary file (ZIP) metadata.
    let bin_out = load_zip_entry_preview(
        &cache,
        &mk_entry("bin.txt", EntryKind::File, false),
        None,
        &|| false,
    )
    .expect("bin fallback");
    assert_eq!(bin_out.kind_label, "Binary file (ZIP)");
    assert!(matches!(
        bin_out.payload,
        PreviewPayload::Metadata(ref meta)
            if meta.note.as_deref().is_some_and(|n| n.contains("Binary"))
    ));

    let bad_utf8_out = load_zip_entry_preview(
        &cache,
        &mk_entry("latin1.txt", EntryKind::File, false),
        None,
        &|| false,
    )
    .expect("utf8 fallback");
    assert_eq!(bad_utf8_out.kind_label, "Binary file (ZIP)");
    assert!(matches!(
        bad_utf8_out.payload,
        PreviewPayload::Metadata(ref meta)
            if meta.note.as_deref().is_some_and(|n| n.contains("UTF-8"))
    ));

    // 5. Images <= 4 MiB decode in memory via StartImageBytes (PNG + SVG).
    let png_entry = mk_entry("icon.png", EntryKind::File, false);
    assert!(is_zip_preview_decompressible(
        &png_entry,
        index.lookup_node("icon.png")
    ));
    let png_out = load_zip_entry_preview(&cache, &png_entry, None, &|| false).expect("png");
    match png_out.payload {
        PreviewPayload::StartImageBytes {
            bytes,
            is_svg,
            fallback_meta,
        } => {
            assert_eq!(bytes.as_ref(), crate::branding::APP_ICON_PNG);
            assert!(!is_svg);
            assert!(!fallback_meta.thumbnail_eligible);
        }
        other => panic!("expected StartImageBytes for png, got {other:?}"),
    }

    let svg_out = load_zip_entry_preview(
        &cache,
        &mk_entry("logo.svg", EntryKind::File, false),
        None,
        &|| false,
    )
    .expect("svg");
    assert!(matches!(
        svg_out.payload,
        PreviewPayload::StartImageBytes { is_svg: true, .. }
    ));

    // 6. Oversized image (> 4 MiB) skips decompression upfront with explicit 4 MiB note.
    let huge_entry = mk_entry("huge.png", EntryKind::File, false);
    let huge_node = index.lookup_node("huge.png");
    assert!(!is_zip_preview_decompressible(&huge_entry, huge_node));
    assert!(is_zip_oversized_image(&huge_entry, huge_node));
    let huge_out = load_zip_entry_preview(&cache, &huge_entry, None, &|| false).expect("huge");
    assert!(matches!(
        huge_out.payload,
        PreviewPayload::Metadata(ref meta)
            if meta.note.as_deref().is_some_and(|n| n.contains("4 MiB"))
    ));

    // 7. Encrypted, unsupported method, corrupt CRC, dir, symlink, PDF, media, nested zip fall back safely.
    for (name, kind, is_symlink) in [
        ("secret.txt", EntryKind::File, false),
        ("data.txt", EntryKind::File, false),
        ("doc.pdf", EntryKind::File, false),
        ("clip.mp4", EntryKind::File, false),
        ("song.mp3", EntryKind::File, false),
        ("nested.zip", EntryKind::File, false),
        ("subdir", EntryKind::Directory, false),
        ("link.rs", EntryKind::File, true),
    ] {
        let entry = mk_entry(name, kind, is_symlink);
        assert!(
            !is_zip_preview_decompressible(&entry, index.lookup_node(name)),
            "expected {name} to stay metadata-only"
        );
        let out = load_zip_entry_preview(&cache, &entry, None, &|| false).expect(name);
        assert!(matches!(out.payload, PreviewPayload::Metadata(_)), "{name}");
    }

    let corrupt_out = load_zip_entry_preview(
        &cache,
        &mk_entry("corrupt.rs", EntryKind::File, false),
        None,
        &|| false,
    )
    .expect("corrupt fallback");
    assert!(matches!(
        corrupt_out.payload,
        PreviewPayload::Metadata(ref meta)
            if meta.note.as_deref().is_some_and(|n| n.contains("CRC-32"))
    ));
}

#[test]
fn named_pipe_fifo_falls_back_to_metadata_without_blocking() {
    let dir = TestDir::new("preview-fifo");
    let fifo = dir.join("events.txt");
    let status = std::process::Command::new("/usr/bin/mkfifo")
        .arg(&fifo)
        .status()
        .expect("run mkfifo");
    assert!(status.success(), "mkfifo failed");

    let outcome = load_preview(&fifo, EntryKind::File, None, SystemTime::now());
    match outcome.payload {
        PreviewPayload::Metadata(meta) => {
            assert!(
                meta.note
                    .as_deref()
                    .is_some_and(|n| n.contains("Special file")),
                "expected special file fallback note, got {:?}",
                meta.note
            );
        }
        other => panic!("expected Metadata fallback for FIFO, got {other:?}"),
    }
}
