//! Deterministic headless devtools scenes for visual verification (`--scene`, `--snap`, `--tree`).

use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;

use rune::{DragOperations, ImageCache, MediaStream, Mods, Player, TextEdit};
use rune_highlights::Lang;
use rune_kit_core::ansi_log::AnsiLog;
use rune_kit_core::diff::{self, DiffMode};

use crate::app::{
    ActiveDragState, ActiveOp, AppState, BatchProgress, ConflictPrompt, DragSourceItem, DropTarget,
    ExternalDropState, FileDragPayload, HoveredDropTarget, LiveOpProgress, NewFileMeta,
    NewFolderMeta, OpProgressKind, PathJumpMeta, QueuedTransfer, QuickAccessItem, QuickAccessKind,
    RemoteDeletePrompt, RenameMeta,
};
use crate::dir_size::{DirSizeResult, PaneDirSizeResult};
use crate::editor::{EditorOption, EditorPreference, KnownEditor};
use crate::fs::{DirEntry, EntryKind, SortColumn, SortDirection, SortSpec};
use crate::location::{Location, RemotePath, SshTarget, ZipPath};
use crate::ops::{self, ConflictInfo, TransferControl, TransferItem, TransferKind};
use crate::pane::{PaneSide, PaneState};
use crate::preview::{
    self, AnsiLogPreviewMeta, ArchiveEntry, ArchivePreview, DiffPreviewMeta, ImagePreview,
    ImageStatus, MarkdownPreview, MediaKind, MediaPreview, MermaidPreview, MetadataPreview,
    PdfDocumentPreview, PreviewContent, PreviewState, ThumbnailPreview,
};
use crate::ssh::config::SshHostEntry;
use crate::terminal::{KnownTerminal, TerminalOption, TerminalPreference};

/// Setup callback type for a headless devtools demo scene.
pub type SceneFn = fn(&mut AppState);

/// Registry of all headless devtools scenes exposed via `--scene <name>`.
pub const SCENES: &[(&str, SceneFn)] = &[
    ("default", scene_default),
    ("right-active", scene_right_active),
    ("error", scene_error),
    ("preview-code", scene_preview_code),
    ("preview-markdown", scene_preview_markdown),
    ("preview-mermaid", scene_preview_mermaid),
    ("preview-diff", scene_preview_diff),
    ("preview-ansi-log", scene_preview_ansi_log),
    ("preview-image", scene_preview_image),
    ("preview-pdf", scene_preview_pdf),
    ("preview-video", scene_preview_video),
    ("preview-audio", scene_preview_audio),
    ("preview-archive", scene_preview_archive),
    ("preview-metadata", scene_preview_metadata),
    ("quick-look-thumbnail", scene_quick_look_thumbnail),
    ("conflict-banner", scene_conflict_banner),
    ("conflict-same-dir", scene_conflict_same_dir),
    ("path-jump", scene_path_jump),
    ("inline-rename", scene_inline_rename),
    ("new-folder", scene_new_folder),
    ("new-file", scene_new_file),
    ("sorted-hidden", scene_sorted_hidden),
    ("multi-select", scene_multi_select),
    ("conflict-batch", scene_conflict_batch),
    ("quick-filter", scene_quick_filter),
    ("bookmarks-popover", scene_bookmarks_popover),
    ("terminal-picker", scene_terminal_picker),
    ("editor-picker", scene_editor_picker),
    ("drag-drop", scene_drag_drop),
    ("external-drop", scene_external_drop),
    ("op-progress", scene_op_progress),
    ("dir-size", scene_dir_size),
    ("ssh-remote", scene_ssh_remote),
    ("connect-server", scene_connect_server),
    ("remote-delete-banner", scene_remote_delete_banner),
    ("remote-transfer-progress", scene_remote_transfer_progress),
    ("remote-quick-look", scene_remote_quick_look),
    ("bookmarks-remote", scene_bookmarks_remote),
    ("zip-browsing", scene_zip_browsing),
    ("zip-preview", scene_zip_preview),
];

fn demo_left_pane() -> PaneState {
    let base = PathBuf::from("/Users/demo/Projects/zeropane");
    PaneState::with_entries(
        base.clone(),
        vec![
            DirEntry::parent_row(PathBuf::from("/Users/demo/Projects")),
            DirEntry::from_parts(
                "assets".to_owned(),
                base.join("assets"),
                EntryKind::Directory,
                None,
                "2m ago".to_owned(),
            ),
            DirEntry::from_parts(
                "design".to_owned(),
                base.join("design"),
                EntryKind::Directory,
                None,
                "5m ago".to_owned(),
            ),
            DirEntry::from_parts(
                "src".to_owned(),
                base.join("src"),
                EntryKind::Directory,
                None,
                "2m ago".to_owned(),
            ),
            DirEntry::from_parts(
                "app.rs".to_owned(),
                base.join("app.rs"),
                EntryKind::File,
                Some(5_100),
                "2m ago".to_owned(),
            ),
            DirEntry::from_parts(
                "Cargo.lock".to_owned(),
                base.join("Cargo.lock"),
                EntryKind::File,
                Some(4_100),
                "2m ago".to_owned(),
            ),
            DirEntry::from_parts(
                "Cargo.toml".to_owned(),
                base.join("Cargo.toml"),
                EntryKind::File,
                Some(342),
                "2m ago".to_owned(),
            ),
            DirEntry::from_parts(
                "LICENSE".to_owned(),
                base.join("LICENSE"),
                EntryKind::File,
                Some(1_100),
                "2m ago".to_owned(),
            ),
            DirEntry::from_parts(
                "main.rs".to_owned(),
                base.join("main.rs"),
                EntryKind::File,
                Some(2_600),
                "2m ago".to_owned(),
            ),
            DirEntry::from_parts(
                "README.md".to_owned(),
                base.join("README.md"),
                EntryKind::File,
                Some(1_800),
                "2m ago".to_owned(),
            ),
            DirEntry::from_parts(
                "ui.rs".to_owned(),
                base.join("ui.rs"),
                EntryKind::File,
                Some(6_400),
                "2m ago".to_owned(),
            ),
        ],
        8,
    )
}

fn demo_right_pane() -> PaneState {
    let base = PathBuf::from("/Users/demo/Applications");
    PaneState::with_entries(
        base.clone(),
        vec![
            DirEntry::parent_row(PathBuf::from("/Users/demo")),
            DirEntry::from_parts(
                "Utilities".to_owned(),
                base.join("Utilities"),
                EntryKind::Directory,
                None,
                "3d ago".to_owned(),
            ),
            DirEntry::from_parts(
                "Ghostty.app".to_owned(),
                base.join("Ghostty.app"),
                EntryKind::AppBundle,
                None,
                "2h ago".to_owned(),
            ),
            DirEntry::from_parts(
                "Safari.app".to_owned(),
                base.join("Safari.app"),
                EntryKind::AppBundle,
                None,
                "1d ago".to_owned(),
            ),
            DirEntry::from_parts(
                "ReleaseNotes.md".to_owned(),
                base.join("ReleaseNotes.md"),
                EntryKind::File,
                Some(12_400),
                "14m ago".to_owned(),
            ),
            DirEntry::from_parts(
                "zeropane.dmg".to_owned(),
                base.join("zeropane.dmg"),
                EntryKind::File,
                Some(4_800_000),
                "2026-12-10".to_owned(),
            ),
        ],
        2,
    )
}

fn apply_demo_scene(state: &mut AppState, active: PaneSide) {
    state.reset_for_scene(
        demo_left_pane(),
        demo_right_pane(),
        active,
        Some(PathBuf::from("/Users/demo")),
    );
}

fn scene_default(state: &mut AppState) {
    apply_demo_scene(state, PaneSide::Left);
}

fn scene_right_active(state: &mut AppState) {
    apply_demo_scene(state, PaneSide::Right);
}

fn scene_error(state: &mut AppState) {
    apply_demo_scene(state, PaneSide::Right);
    let generation = state
        .right
        .begin_navigation(PathBuf::from("/Users/demo/Library/Protected"), None);
    state.apply_listing_result(
        PaneSide::Right,
        generation,
        Err("Permission denied: /Users/demo/Library/Protected".to_owned()),
    );
}

fn scene_preview_code(state: &mut AppState) {
    apply_demo_scene(state, PaneSide::Left);
    let sample_code = concat!(
        "use rune::{App, AppSpec, ColorScheme, MacWindowOptions};\n",
        "use std::path::PathBuf;\n",
        "\n",
        "/// Launches the lightweight dual-pane macOS file manager.\n",
        "fn main() {\n",
        "    rune::prewarm_gpu();\n",
        "    let start_dir = PathBuf::from(\"/Users/demo/Projects/zeropane\");\n",
        "    let spec = AppSpec::new(\"zeropane\", (1200.0, 760.0), init, view);\n",
        "    App::new(spec)\n",
        "        .color_scheme(ColorScheme::Dark)\n",
        "        .frame_latency(1)\n",
        "        .macos_window(MacWindowOptions::default())\n",
        "        .run();\n",
        "}\n",
    );
    if let Some(entry) = state.left.selected_entry().cloned() {
        let lang = Lang::from_name("rust").unwrap_or(Lang::PLAIN);
        let text_preview = preview::highlight_text_source(
            sample_code,
            lang,
            entry.size_bytes.unwrap_or(2_600),
            false,
        );
        state.preview = Some(PreviewState::ready(
            PaneSide::Right,
            &entry,
            "Rust source file",
            PreviewContent::Text(text_preview),
        ));
    }
}

fn make_scene_image(width: u32, height: u32, pixel: impl Fn(u32, u32) -> [u8; 3]) -> rune::Image {
    let mut rgba = vec![0u8; (width * height * 4) as usize];
    for y in 0..height {
        for x in 0..width {
            let idx = ((y * width + x) * 4) as usize;
            let [r, g, b] = pixel(x, y);
            rgba[idx] = r;
            rgba[idx + 1] = g;
            rgba[idx + 2] = b;
            rgba[idx + 3] = 255;
        }
    }
    let cache = ImageCache::new(Arc::new(|| {}));
    let image = cache.rgba(width, height, rgba);
    let _ = image.wait();
    image
}

fn demo_file_meta(
    kind_label: &str,
    size_label: &str,
    modified_label: &str,
    display_path: &str,
) -> MetadataPreview {
    MetadataPreview {
        kind_label: kind_label.to_owned(),
        size_label: size_label.to_owned(),
        packed_label: None,
        dir_size: crate::preview::DirSizeDisplay::None,
        modified_label: modified_label.to_owned(),
        permissions_label: "rw-r--r-- (0644)".to_owned(),
        item_count_label: None,
        display_path: display_path.to_owned(),
        note: None,
        thumbnail_eligible: false,
        thumbnail: None,
    }
}

fn scene_preview_image(state: &mut AppState) {
    apply_demo_scene(state, PaneSide::Left);
    let entry = DirEntry::from_parts(
        "wallpaper-dark.png".to_owned(),
        PathBuf::from("/Users/demo/Projects/zeropane/design/wallpaper-dark.png"),
        EntryKind::File,
        Some(184_200),
        "5m ago".to_owned(),
    );
    let (width, height) = (320u32, 200u32);
    let image = make_scene_image(width, height, |x, y| {
        let fx = x as f32 / width as f32;
        let fy = y as f32 / height as f32;
        [
            (28.0 + 90.0 * fx) as u8,
            (46.0 + 115.0 * (1.0 - fy)) as u8,
            (92.0 + 130.0 * (fx * 0.5 + fy * 0.5)) as u8,
        ]
    });
    let fallback_meta = demo_file_meta(
        "PNG image",
        "184.2 KB (184200 bytes)",
        "5m ago",
        "~/Projects/zeropane/design/wallpaper-dark.png",
    );

    state.preview = Some(PreviewState::ready(
        PaneSide::Right,
        &entry,
        "PNG image",
        PreviewContent::Image(ImagePreview {
            image,
            status: ImageStatus::Ready([width, height]),
            fallback_meta,
        }),
    ));
}

fn scene_preview_pdf(state: &mut AppState) {
    apply_demo_scene(state, PaneSide::Left);
    let entry = DirEntry::from_parts(
        "zeropane-architecture.pdf".to_owned(),
        PathBuf::from("/Users/demo/Projects/zeropane/docs/zeropane-architecture.pdf"),
        EntryKind::File,
        Some(428_400),
        "4m ago".to_owned(),
    );

    // Build a deterministic portrait white PDF page mockup with header accent and body line bars.
    let (width, height) = (340u32, 440u32);
    let image = make_scene_image(width, height, |x, y| {
        if (36..58).contains(&y) && (32..220).contains(&x) {
            [38, 66, 118]
        } else if (68..72).contains(&y) && (32..308).contains(&x) {
            [205, 214, 228]
        } else if (96..360).contains(&y)
            && (y - 96) % 22 < 8
            && (32..if (y / 22) % 3 == 0 { 248 } else { 300 }).contains(&x)
        {
            [72, 82, 98]
        } else if (396..404).contains(&y) && (144..196).contains(&x) {
            [148, 158, 174]
        } else {
            [252, 252, 254]
        }
    });
    let fallback_meta = demo_file_meta(
        "PDF document",
        "428.4 KB (428400 bytes)",
        "4m ago",
        "~/Projects/zeropane/docs/zeropane-architecture.pdf",
    );

    state.preview = Some(PreviewState::ready(
        PaneSide::Right,
        &entry,
        "PDF document",
        PreviewContent::Pdf(PdfDocumentPreview::ready(
            None,
            5,
            0,
            image,
            [width, height],
            fallback_meta,
        )),
    ));
}

fn scene_preview_video(state: &mut AppState) {
    apply_demo_scene(state, PaneSide::Left);
    let entry = DirEntry::from_parts(
        "zeropane-demo.mp4".to_owned(),
        PathBuf::from("/Users/demo/Projects/zeropane/design/zeropane-demo.mp4"),
        EntryKind::File,
        Some(4_280_000),
        "2m ago".to_owned(),
    );

    // Deterministic 16:9 synthetic poster frame (zero committed binary fixtures).
    let (width, height) = (384u32, 216u32);
    let poster = make_scene_image(width, height, |x, y| {
        let fx = x as f32 / width as f32;
        let fy = y as f32 / height as f32;
        let bar = ((24..38).contains(&y) && (24..180).contains(&x))
            || ((178..188).contains(&y) && (24..360).contains(&x));
        if bar {
            [72, 136, 232]
        } else {
            [
                (20.0 + 42.0 * fx) as u8,
                (28.0 + 54.0 * (1.0 - fy)) as u8,
                (46.0 + 78.0 * (0.4 * fx + 0.6 * (1.0 - fy))) as u8,
            ]
        }
    });
    let fallback_meta = demo_file_meta(
        "MP4 video",
        "4.3 MB (4280000 bytes)",
        "2m ago",
        "~/Projects/zeropane/design/zeropane-demo.mp4",
    );

    state.preview = Some(PreviewState::ready(
        PaneSide::Right,
        &entry,
        "MP4 video",
        PreviewContent::Media(Box::new(MediaPreview::ready_scene(
            MediaKind::Video,
            None,
            Some(poster),
            Some(94.0),
            Some((1920, 1080)),
            true,
            fallback_meta,
        ))),
    ));
}

fn scene_preview_audio(state: &mut AppState) {
    apply_demo_scene(state, PaneSide::Left);
    let entry = DirEntry::from_parts(
        "release-jingle.wav".to_owned(),
        PathBuf::from("/Users/demo/Projects/zeropane/design/release-jingle.wav"),
        EntryKind::File,
        Some(32_044),
        "3m ago".to_owned(),
    );
    let wav = Arc::<[u8]>::from(preview::synth_pcm_wav_bytes(8_000, 16_000));
    let player = Player::audio_stream(MediaStream::from_bytes(wav, "audio/wav", "wav"));
    let fallback_meta = demo_file_meta(
        "WAV audio",
        "32.0 KB (32044 bytes)",
        "3m ago",
        "~/Projects/zeropane/design/release-jingle.wav",
    );
    state.preview = Some(PreviewState::ready(
        PaneSide::Right,
        &entry,
        "WAV audio",
        PreviewContent::Media(Box::new(MediaPreview::ready_scene(
            MediaKind::Audio,
            Some(player),
            None,
            Some(2.0),
            None,
            true,
            fallback_meta,
        ))),
    ));
}

fn scene_preview_markdown(state: &mut AppState) {
    apply_demo_scene(state, PaneSide::Left);
    state.left.select_index(9); // README.md
    let entry = state.left.selected_entry().cloned().unwrap_or_else(|| {
        DirEntry::from_parts(
            "README.md".to_owned(),
            PathBuf::from("/Users/demo/Projects/zeropane/README.md"),
            EntryKind::File,
            Some(1_800),
            "2m ago".to_owned(),
        )
    });

    // Build a deterministic 240x72 gradient banner image to showcase embedded local image rendering.
    let (width, height) = (240u32, 72u32);
    let image = make_scene_image(width, height, |x, y| {
        let fx = x as f32 / width as f32;
        let fy = y as f32 / height as f32;
        [
            (24.0 + 52.0 * fx) as u8,
            (54.0 + 96.0 * (1.0 - fy)) as u8,
            (118.0 + 110.0 * fx) as u8,
        ]
    });

    let sample_md = concat!(
        "# zeropane Quick Look\n\n",
        "Fast **native macOS** preview with *italic*, ~~strike~~, `inline code`, and [Rune docs](https://github.com/anomalyco/rune).\n\n",
        "> Built for minimal memory footprint and **zero idle redraws**.\n\n",
        "## Preview Support\n\n",
        "| Format | Renderer | Idle Cost |\n",
        "| --- | --- | ---: |\n",
        "| `.md` | Rich Markdown + Source toggle | `0 fps` |\n",
        "| `.zip` | Central Directory index | `0 fps` |\n",
        "| `.rs` | Syntax-highlighted virtual rows | `0 fps` |\n\n",
        "- [x] GFM tables & syntax-highlighted fences\n",
        "- [x] Local embedded images & clickable links\n",
        "- [ ] Keep binary lean\n\n",
        "```rust\n",
        "pub fn hello(name: &str) {\n",
        "    println!(\"Hello, {name}!\");\n",
        "}\n",
        "```\n\n",
        "```mermaid\n",
        "flowchart LR\n",
        "  A[Active Pane] -->|Space| B[Quick Look]\n",
        "  B --> C[Zero Idle Redraws]\n",
        "```\n\n",
        "![Banner preview](assets/banner.png)\n",
    );

    state.preview = Some(PreviewState::ready(
        PaneSide::Right,
        &entry,
        "Markdown document",
        PreviewContent::Markdown(MarkdownPreview::rendered(
            sample_md,
            sample_md.len() as u64,
            false,
            vec![("assets/banner.png".to_owned(), image)],
        )),
    ));
}

fn scene_preview_mermaid(state: &mut AppState) {
    apply_demo_scene(state, PaneSide::Left);
    let entry = DirEntry::from_parts(
        "architecture.mmd".to_owned(),
        PathBuf::from("/Users/demo/Projects/zeropane/docs/architecture.mmd"),
        EntryKind::File,
        Some(256),
        "2m ago".to_owned(),
    );
    let sample_mmd = concat!(
        "flowchart TD\n",
        "  A[Cursor Moves] --> B[Latest Debounce]\n",
        "  B --> C{Classify File}\n",
        "  C -->|PDF| D[CoreGraphics Page]\n",
        "  C -->|Diff| E[Virtualized DiffView]\n",
        "  C -->|Mermaid| F[Native Rune Diagram]\n",
        "  D & E & F --> G[0 FPS at Rest]\n",
    );
    state.preview = Some(PreviewState::ready(
        PaneSide::Right,
        &entry,
        "Mermaid diagram",
        PreviewContent::Mermaid(MermaidPreview::rendered(
            sample_mmd,
            sample_mmd.len() as u64,
            false,
        )),
    ));
}

fn scene_preview_diff(state: &mut AppState) {
    apply_demo_scene(state, PaneSide::Left);
    let entry = DirEntry::from_parts(
        "quick-look-improvements.diff".to_owned(),
        PathBuf::from("/Users/demo/Projects/zeropane/quick-look-improvements.diff"),
        EntryKind::File,
        Some(640),
        "1m ago".to_owned(),
    );
    let sample_diff = concat!(
        "diff --git a/src/preview.rs b/src/preview.rs\n",
        "--- a/src/preview.rs\n",
        "+++ b/src/preview.rs\n",
        "@@ -410,7 +410,12 @@ pub fn classify_path(path: &Path, entry_kind: EntryKind) -> PreviewKind {\n",
        "     if matches!(ext.as_str(), \"md\" | \"markdown\") {\n",
        "         return PreviewKind::Markdown { kind_label: \"Markdown document\" };\n",
        "     }\n",
        "-    if matches!(ext.as_str(), \"diff\" | \"patch\") {\n",
        "-        return PreviewKind::PlainText { kind_label: \"Plain text\" };\n",
        "+    if matches!(ext.as_str(), \"mmd\" | \"mermaid\") {\n",
        "+        return PreviewKind::Mermaid { kind_label: \"Mermaid diagram\" };\n",
        "+    }\n",
        "+    if matches!(ext.as_str(), \"diff\" | \"patch\") {\n",
        "+        return PreviewKind::Diff { kind_label: \"Diff patch\" };\n",
        "     }\n",
    );
    let files = diff::parse(sample_diff);
    let file_count = files.len();
    let (additions, deletions) = preview::count_diff_lines(&files);
    state.diff_preview_state.set_files(files);
    state.diff_preview_state.set_mode(DiffMode::Unified);
    state.diff_preview_state.set_wrap(state.preview_wrap);
    state.preview = Some(PreviewState::ready(
        PaneSide::Right,
        &entry,
        "Diff patch",
        PreviewContent::Diff(DiffPreviewMeta {
            file_count,
            additions,
            deletions,
            total_bytes: sample_diff.len() as u64,
            shown_bytes: sample_diff.len(),
            truncated: false,
            mode: DiffMode::Unified,
        }),
    ));
}

fn scene_preview_ansi_log(state: &mut AppState) {
    apply_demo_scene(state, PaneSide::Left);
    let entry = DirEntry::from_parts(
        "cargo-test.log".to_owned(),
        PathBuf::from("/Users/demo/Projects/zeropane/cargo-test.log"),
        EntryKind::File,
        Some(512),
        "just now".to_owned(),
    );
    let sample_log = concat!(
        "\x1b[1;36m   Compiling\x1b[0m zeropane v0.2.4 (/Users/demo/Projects/zeropane)\n",
        "\x1b[1;32m    Finished\x1b[0m `test` profile [unoptimized + debuginfo] in 1.12s\n",
        "\x1b[1m     Running\x1b[0m unittests src/main.rs\n",
        "\n",
        "test preview::tests::load_pdf_preview ... \x1b[32mok\x1b[0m\n",
        "test preview::tests::load_mermaid_preview ... \x1b[32mok\x1b[0m\n",
        "test preview::tests::load_diff_preview ... \x1b[32mok\x1b[0m\n",
        "test ui::tests::quick_look_ansi_log ... \x1b[33mwarn: slow io\x1b[0m \x1b[32mok\x1b[0m\n",
        "\n",
        "test result: \x1b[1;32mok\x1b[0m. 122 passed; \x1b[31m0 failed\x1b[0m; 0 ignored\n",
    );
    state.ansi_log_state = AnsiLog::parse(sample_log);
    state.preview = Some(PreviewState::ready(
        PaneSide::Right,
        &entry,
        "ANSI log",
        PreviewContent::AnsiLog(AnsiLogPreviewMeta {
            total_bytes: sample_log.len() as u64,
            shown_bytes: sample_log.len(),
            truncated: false,
        }),
    ));
}

fn scene_preview_archive(state: &mut AppState) {
    apply_demo_scene(state, PaneSide::Left);
    let entry = DirEntry::from_parts(
        "zeropane-v0.2.4-macos.zip".to_owned(),
        PathBuf::from("/Users/demo/Projects/zeropane/zeropane-v0.2.4-macos.zip"),
        EntryKind::File,
        Some(4_120_000),
        "3m ago".to_owned(),
    );
    let archive = ArchivePreview {
        entries: vec![
            ArchiveEntry {
                path: "docs/".to_owned(),
                is_dir: true,
                uncompressed_size: 0,
                compressed_size: 0,
                encrypted: false,
            },
            ArchiveEntry {
                path: "docs/architecture-and-very-long-release-notes-overview.md".to_owned(),
                is_dir: false,
                uncompressed_size: 18_420,
                compressed_size: 6_140,
                encrypted: false,
            },
            ArchiveEntry {
                path: "docs/README.md".to_owned(),
                is_dir: false,
                uncompressed_size: 4_200,
                compressed_size: 1_820,
                encrypted: false,
            },
            ArchiveEntry {
                path: "docs/リリースノート.md".to_owned(),
                is_dir: false,
                uncompressed_size: 3_120,
                compressed_size: 1_450,
                encrypted: false,
            },
            ArchiveEntry {
                path: "secrets/signing-credentials.p12".to_owned(),
                is_dir: false,
                uncompressed_size: 4_096,
                compressed_size: 3_980,
                encrypted: true,
            },
            ArchiveEntry {
                path: "zeropane.app/".to_owned(),
                is_dir: true,
                uncompressed_size: 0,
                compressed_size: 0,
                encrypted: false,
            },
            ArchiveEntry {
                path: "zeropane.app/Contents/Info.plist".to_owned(),
                is_dir: false,
                uncompressed_size: 1_640,
                compressed_size: 720,
                encrypted: false,
            },
            ArchiveEntry {
                path: "zeropane.app/Contents/MacOS/zeropane".to_owned(),
                is_dir: false,
                uncompressed_size: 12_368_524,
                compressed_size: 4_105_890,
                encrypted: false,
            },
        ],
        total_entries: 8,
        total_uncompressed: 12_400_000,
        total_compressed: 4_120_000,
        has_encrypted: true,
        truncated: false,
    };
    state.preview = Some(PreviewState::ready(
        PaneSide::Right,
        &entry,
        "ZIP archive",
        PreviewContent::Archive(archive),
    ));
}

fn scene_preview_metadata(state: &mut AppState) {
    apply_demo_scene(state, PaneSide::Right);
    state.right.select_index(5); // zeropane.dmg
    if let Some(entry) = state.right.selected_entry().cloned() {
        let meta = MetadataPreview {
            kind_label: "macOS Disk Image".to_owned(),
            size_label: "4.8 MB (4800000 bytes)".to_owned(),
            packed_label: None,
            dir_size: crate::preview::DirSizeDisplay::None,
            modified_label: "2026-12-10".to_owned(),
            permissions_label: "rw-r--r-- (0644)".to_owned(),
            item_count_label: None,
            display_path: "~/Applications/zeropane.dmg".to_owned(),
            note: Some(
                "Preview for this file type is not yet supported — press Return to open with the default macOS app."
                    .to_owned(),
            ),
            thumbnail_eligible: false,
            thumbnail: None,
        };
        state.preview = Some(PreviewState::ready(
            PaneSide::Left,
            &entry,
            "macOS Disk Image",
            PreviewContent::Metadata(meta),
        ));
    }
}

fn scene_quick_look_thumbnail(state: &mut AppState) {
    apply_demo_scene(state, PaneSide::Left);
    let entry = DirEntry::from_parts(
        "Q4-Roadmap.docx".to_owned(),
        PathBuf::from("/Users/demo/Documents/Q4-Roadmap.docx"),
        EntryKind::File,
        Some(428_400),
        "12m ago".to_owned(),
    );

    // Deterministic portrait document mockup uploaded via ImageCache::rgba.
    let (width, height) = (340u32, 440u32);
    let image = make_scene_image(width, height, |x, y| {
        if (0..56).contains(&y) {
            [36, 86, 168]
        } else if (80..96).contains(&y) && (32..240).contains(&x) {
            [42, 54, 74]
        } else if (114..118).contains(&y) && (32..308).contains(&x) {
            [208, 216, 228]
        } else if (136..244).contains(&y) && (32..308).contains(&x) {
            // Subtle chart/card block inside the document page
            if (154..228).contains(&y) && (56..96).contains(&x) {
                [68, 132, 224]
            } else if (174..228).contains(&y) && (116..156).contains(&x) {
                [84, 178, 152]
            } else if (146..228).contains(&y) && (176..216).contains(&x) {
                [236, 156, 74]
            } else if (164..228).contains(&y) && (236..276).contains(&x) {
                [148, 118, 228]
            } else {
                [238, 242, 248]
            }
        } else if (264..392).contains(&y)
            && (y - 264) % 20 < 8
            && (32..if (y / 20) % 3 == 0 { 236 } else { 300 }).contains(&x)
        {
            [82, 92, 108]
        } else {
            [252, 252, 254]
        }
    });

    let mut meta = demo_file_meta(
        "Word document",
        "428.4 KB (428400 bytes)",
        "12m ago",
        "~/Documents/Q4-Roadmap.docx",
    );
    meta.thumbnail_eligible = true;
    meta.thumbnail = Some(ThumbnailPreview {
        image,
        status: ImageStatus::Ready([width, height]),
    });

    state.preview = Some(PreviewState::ready(
        PaneSide::Right,
        &entry,
        "Word document",
        PreviewContent::Metadata(meta),
    ));
}

fn scene_conflict_banner(state: &mut AppState) {
    apply_demo_scene(state, PaneSide::Left);
    state.pending_conflict = Some(ConflictPrompt::single(ConflictInfo {
        kind: TransferKind::Copy,
        src: Location::local("/Users/demo/Projects/zeropane/README.md"),
        dst_dir: Location::local("/Users/demo/Applications"),
        target_name: "README.md".to_owned(),
        allow_overwrite: true,
    }));
}

fn scene_conflict_same_dir(state: &mut AppState) {
    apply_demo_scene(state, PaneSide::Left);
    state.right = demo_left_pane();
    state.pending_conflict = Some(ConflictPrompt::single(ConflictInfo {
        kind: TransferKind::Copy,
        src: Location::local("/Users/demo/Projects/zeropane/main.rs"),
        dst_dir: Location::local("/Users/demo/Projects/zeropane"),
        target_name: "main.rs".to_owned(),
        allow_overwrite: false,
    }));
}

fn scene_path_jump(state: &mut AppState) {
    apply_demo_scene(state, PaneSide::Left);
    let mut edit = TextEdit::new("~/Projects/zeropane");
    edit.anchor = 0;
    edit.focus = edit.text.len();
    state.path_jump_edit = edit;
    state.path_jump = Some(PathJumpMeta {
        target_pane: PaneSide::Left,
        error: None,
    });
}

fn scene_inline_rename(state: &mut AppState) {
    apply_demo_scene(state, PaneSide::Left);
    let index = state.left.selected;
    if let Some(entry) = state.left.selected_entry().cloned() {
        let selection_end = ops::rename_selection_end(&entry.name, entry.kind);
        let mut edit = TextEdit::new(entry.name.clone());
        edit.anchor = 0;
        edit.focus = selection_end;
        edit.focused = true;
        state.rename_edit = edit;
        state.rename = Some(RenameMeta {
            side: PaneSide::Left,
            index,
            src_path: entry.path,
            original_name: entry.name,
            error: None,
        });
    }
}

fn scene_new_folder(state: &mut AppState) {
    apply_demo_scene(state, PaneSide::Left);
    let mut edit = TextEdit::new("untitled folder");
    edit.anchor = 0;
    edit.focus = edit.text.len();
    edit.focused = true;
    state.new_folder_edit = edit;
    state.new_folder = Some(NewFolderMeta {
        side: PaneSide::Left,
        parent_dir: state.left.cwd.clone(),
        error: None,
    });
}

fn scene_new_file(state: &mut AppState) {
    apply_demo_scene(state, PaneSide::Left);
    let mut edit = TextEdit::default();
    edit.focused = true;
    state.new_file_edit = edit;
    state.new_file = Some(NewFileMeta {
        side: PaneSide::Left,
        parent_dir: state.left.cwd.clone(),
        error: None,
    });
}

fn scene_sorted_hidden(state: &mut AppState) {
    apply_demo_scene(state, PaneSide::Left);
    state.show_hidden = false;
    state
        .left
        .set_sort(SortSpec::new(SortColumn::Size, SortDirection::Descending));
    state
        .right
        .set_sort(SortSpec::new(SortColumn::Name, SortDirection::Descending));
}

fn scene_multi_select(state: &mut AppState) {
    apply_demo_scene(state, PaneSide::Left);
    let _ = state.left.select_index(3);
    let _ = state.left.select_range_to(6);
    let _ = state.right.select_index(2);
    let _ = state.right.select_range_to(3);
}

fn scene_conflict_batch(state: &mut AppState) {
    scene_multi_select(state);
    state.pending_conflict = Some(ConflictPrompt {
        info: ConflictInfo {
            kind: TransferKind::Copy,
            src: Location::local("/Users/demo/Projects/zeropane/README.md"),
            dst_dir: Location::local("/Users/demo/Applications"),
            target_name: "README.md".to_owned(),
            allow_overwrite: true,
        },
        remaining: VecDeque::from([
            QueuedTransfer {
                kind: TransferKind::Copy,
                item: TransferItem {
                    src: Location::local("/Users/demo/Projects/zeropane/Cargo.toml"),
                    dst_dir: Location::local("/Users/demo/Applications"),
                },
            },
            QueuedTransfer {
                kind: TransferKind::Copy,
                item: TransferItem {
                    src: Location::local("/Users/demo/Projects/zeropane/main.rs"),
                    dst_dir: Location::local("/Users/demo/Applications"),
                },
            },
        ]),
        progress: BatchProgress::batch(TransferKind::Copy, 3, Some(PaneSide::Left)),
        apply_to_all_checked: true,
    });
}

fn scene_quick_filter(state: &mut AppState) {
    apply_demo_scene(state, PaneSide::Left);
    state.left.record_history(&crate::location::Location::local(
        "/Users/demo/Projects/zeropane/src",
    ));
    state.left.filter_open = true;
    state.left_filter_edit = TextEdit::new("rs".to_owned());
    let _ = state
        .left
        .set_filter_query("rs".to_owned(), state.show_hidden);
}

fn scene_bookmarks_popover(state: &mut AppState) {
    apply_demo_scene(state, PaneSide::Left);
    state.bookmarks = vec![
        Location::local("/Users/demo/Projects/zeropane"),
        Location::local("/Users/demo/Documents/Notes"),
        Location::local("/Users/demo/Downloads/Releases"),
    ];
    state.open_bookmarks_popover_with_items(vec![
        QuickAccessItem {
            kind: QuickAccessKind::Home,
            path: PathBuf::from("/Users/demo"),
        },
        QuickAccessItem {
            kind: QuickAccessKind::Desktop,
            path: PathBuf::from("/Users/demo/Desktop"),
        },
        QuickAccessItem {
            kind: QuickAccessKind::Documents,
            path: PathBuf::from("/Users/demo/Documents"),
        },
        QuickAccessItem {
            kind: QuickAccessKind::Downloads,
            path: PathBuf::from("/Users/demo/Downloads"),
        },
        QuickAccessItem {
            kind: QuickAccessKind::Applications,
            path: PathBuf::from("/Applications"),
        },
        QuickAccessItem {
            kind: QuickAccessKind::Volumes,
            path: PathBuf::from("/Volumes"),
        },
    ]);
}

fn scene_drag_drop(state: &mut AppState) {
    apply_demo_scene(state, PaneSide::Left);
    let _ = state.left.select_index(3);
    let _ = state.left.select_range_to(5);
    let dragged_entries = state.left.action_targets();
    let items: Vec<DragSourceItem> = dragged_entries
        .iter()
        .map(|entry| DragSourceItem {
            path: entry.path.clone(),
            name: entry.name.clone(),
            kind: entry.kind,
        })
        .collect();
    let source_paths: HashSet<Location> = items.iter().map(|i| i.path.clone()).collect();
    let target_dir = state
        .right
        .entries
        .iter()
        .enumerate()
        .find(|(_, entry)| entry.kind == EntryKind::Directory)
        .map(|(index, entry)| (index, entry.path.clone()));
    let hovered_target = target_dir.map(|(index, path)| HoveredDropTarget {
        target: DropTarget::DirectoryRow {
            side: PaneSide::Right,
            index,
            path: path.clone(),
        },
        dst_dir: path,
        dst_dev_id: Some(1),
    });
    state.active_mods = Mods::ALT;
    state.active_drag = Some(ActiveDragState {
        payload: FileDragPayload {
            source_side: PaneSide::Left,
            source_dev_id: Some(1),
            items,
        },
        source_paths,
        hovered_target,
        hovered_read_only_zip: None,
    });
    state.left.bump_revision();
    state.right.bump_revision();
}

fn scene_external_drop(state: &mut AppState) {
    apply_demo_scene(state, PaneSide::Left);
    let target_dir = state
        .right
        .entries
        .iter()
        .enumerate()
        .find(|(_, entry)| entry.kind == EntryKind::Directory)
        .map(|(index, entry)| (index, entry.path.clone()));
    let hovered_target = target_dir.map(|(index, path)| HoveredDropTarget {
        target: DropTarget::DirectoryRow {
            side: PaneSide::Right,
            index,
            path: path.clone(),
        },
        dst_dir: path,
        dst_dev_id: None,
    });
    state.external_drop = Some(ExternalDropState {
        drag_id: None,
        source_probe_path: None,
        source_dev_id: Some(1),
        source_ephemeral: false,
        mods: Mods::NONE,
        allowed: DragOperations::COPY | DragOperations::MOVE,
        resolved_kind: TransferKind::Move,
        source_paths: Vec::new(),
        hovered_target,
        item_count: 2,
    });
    state.right.bump_revision();
}

fn scene_op_progress(state: &mut AppState) {
    apply_demo_scene(state, PaneSide::Left);
    let mut batch = BatchProgress::single(TransferKind::Copy);
    batch.progress_visible = true;
    state.active_op = Some(ActiveOp::for_transfer(
        1,
        VecDeque::new(),
        batch,
        TransferItem {
            src: Location::local("/Users/demo/Projects/zeropane/archive.iso"),
            dst_dir: Location::local("/Users/demo/Applications"),
        },
        TransferControl::new(),
        LiveOpProgress {
            kind: OpProgressKind::Copy,
            entry_name: "archive.iso".to_owned(),
            current_item: 1,
            total_items: 1,
            bytes_done: 900_000_000,
            bytes_total: Some(2_000_000_000),
            files_done: 0,
        },
    ));
}

fn scene_terminal_picker(state: &mut AppState) {
    apply_demo_scene(state, PaneSide::Left);
    state.terminal_app = TerminalPreference::Known(KnownTerminal::Ghostty);
    state.open_terminal_picker_with_items(vec![
        TerminalOption {
            preference: TerminalPreference::Known(KnownTerminal::Terminal),
            display_name: "Terminal".to_owned(),
            app_path: Some(PathBuf::from("/System/Applications/Utilities/Terminal.app")),
            available: true,
            is_default: true,
        },
        TerminalOption {
            preference: TerminalPreference::Known(KnownTerminal::ITerm2),
            display_name: "iTerm2".to_owned(),
            app_path: Some(PathBuf::from("/Applications/iTerm.app")),
            available: true,
            is_default: false,
        },
        TerminalOption {
            preference: TerminalPreference::Known(KnownTerminal::Ghostty),
            display_name: "Ghostty".to_owned(),
            app_path: Some(PathBuf::from("/Applications/Ghostty.app")),
            available: true,
            is_default: false,
        },
        TerminalOption {
            preference: TerminalPreference::Known(KnownTerminal::Alacritty),
            display_name: "Alacritty".to_owned(),
            app_path: Some(PathBuf::from("/Applications/Alacritty.app")),
            available: true,
            is_default: false,
        },
    ]);
}

fn scene_editor_picker(state: &mut AppState) {
    apply_demo_scene(state, PaneSide::Left);
    state.editor_app = Some(EditorPreference::Known(KnownEditor::Zed));
    state.open_editor_picker_with_items(vec![
        EditorOption {
            preference: EditorPreference::Known(KnownEditor::VsCode),
            display_name: "Visual Studio Code".to_owned(),
            app_path: Some(PathBuf::from("/Applications/Visual Studio Code.app")),
            available: true,
        },
        EditorOption {
            preference: EditorPreference::Known(KnownEditor::Cursor),
            display_name: "Cursor".to_owned(),
            app_path: Some(PathBuf::from("/Applications/Cursor.app")),
            available: true,
        },
        EditorOption {
            preference: EditorPreference::Known(KnownEditor::Zed),
            display_name: "Zed".to_owned(),
            app_path: Some(PathBuf::from("/Applications/Zed.app")),
            available: true,
        },
        EditorOption {
            preference: EditorPreference::Known(KnownEditor::TextEdit),
            display_name: "TextEdit".to_owned(),
            app_path: Some(PathBuf::from("/System/Applications/TextEdit.app")),
            available: true,
        },
    ]);
}

fn scene_dir_size(state: &mut AppState) {
    apply_demo_scene(state, PaneSide::Left);
    let base = PathBuf::from("/Users/demo/Projects/zeropane");
    let src_size = DirSizeResult {
        bytes: 684_200,
        file_count: 48,
        skipped_dirs: 0,
    };
    state.left.apply_pane_dir_size(PaneDirSizeResult {
        total: DirSizeResult {
            bytes: 2_925_542,
            file_count: 142,
            skipped_dirs: 0,
        },
        child_sizes: vec![
            (
                base.join("assets"),
                DirSizeResult {
                    bytes: 1_800_000,
                    file_count: 16,
                    skipped_dirs: 0,
                },
            ),
            (
                base.join("design"),
                DirSizeResult {
                    bytes: 420_000,
                    file_count: 8,
                    skipped_dirs: 1,
                },
            ),
            (base.join("src"), src_size),
        ],
    });
    state.left.select_index(3); // `src`
    if let Some(entry) = state.left.selected_entry().cloned() {
        let meta = MetadataPreview {
            kind_label: "Folder".to_owned(),
            size_label: "--".to_owned(),
            packed_label: None,
            dir_size: crate::preview::DirSizeDisplay::Ready(src_size),
            modified_label: "2m ago".to_owned(),
            permissions_label: "rwxr-xr-x (0755)".to_owned(),
            item_count_label: Some("24 items".to_owned()),
            display_path: "~/Projects/zeropane/src".to_owned(),
            note: None,
            thumbnail_eligible: false,
            thumbnail: None,
        };
        state.preview = Some(PreviewState::ready(
            PaneSide::Right,
            &entry,
            "Folder",
            PreviewContent::Metadata(meta),
        ));
    }
}

fn demo_remote_ssh_pane() -> PaneState {
    let target = SshTarget::new("prod-web");
    let base = RemotePath::new(target.clone(), "/var/log");
    let entries = vec![
        DirEntry::parent_row(RemotePath::new(target, "/var")),
        DirEntry::from_parts(
            "nginx".to_owned(),
            base.join("nginx"),
            EntryKind::Directory,
            None,
            "2m ago".to_owned(),
        )
        .with_mode(Some(0o040_755)),
        DirEntry::from_parts(
            "systemd".to_owned(),
            base.join("systemd"),
            EntryKind::Directory,
            None,
            "18m ago".to_owned(),
        )
        .with_mode(Some(0o040_755)),
        DirEntry::from_parts(
            "auth.log".to_owned(),
            base.join("auth.log"),
            EntryKind::File,
            Some(142_800),
            "4m ago".to_owned(),
        )
        .with_mode(Some(0o100_640)),
        DirEntry::from_parts(
            "current".to_owned(),
            base.join("current"),
            EntryKind::File,
            Some(14),
            "1h ago".to_owned(),
        )
        .with_symlink(true)
        .with_mode(Some(0o120_777)),
        DirEntry::from_parts(
            "syslog".to_owned(),
            base.join("syslog"),
            EntryKind::File,
            Some(2_480_128),
            "just now".to_owned(),
        )
        .with_mode(Some(0o100_644)),
        DirEntry::from_parts(
            "ufw.log".to_owned(),
            base.join("ufw.log"),
            EntryKind::File,
            Some(18_432),
            "25m ago".to_owned(),
        )
        .with_mode(Some(0o100_640)),
    ];
    PaneState::with_entries(Location::Ssh(base), entries, 5)
}

fn scene_ssh_remote(state: &mut AppState) {
    state.reset_for_scene(
        demo_remote_ssh_pane(),
        demo_left_pane(),
        PaneSide::Left,
        Some(PathBuf::from("/Users/demo")),
    );
    if let Some(entry) = state.left.selected_entry().cloned() {
        state.preview = Some(PreviewState::remote_metadata(PaneSide::Right, &entry, 1));
    }
}

fn scene_connect_server(state: &mut AppState) {
    state.reset_for_scene(
        demo_remote_ssh_pane(),
        demo_left_pane(),
        PaneSide::Left,
        Some(PathBuf::from("/Users/demo")),
    );
    state.open_connect_server_popover_with_items(
        vec![
            SshHostEntry {
                alias: "prod-web".to_owned(),
                hostname: Some("10.0.1.10".to_owned()),
                user: Some("deploy".to_owned()),
                port: None,
                proxy_jump: Some("bastion".to_owned()),
            },
            SshHostEntry {
                alias: "prod-db".to_owned(),
                hostname: Some("10.0.1.22".to_owned()),
                user: Some("postgres".to_owned()),
                port: Some(2222),
                proxy_jump: Some("bastion".to_owned()),
            },
            SshHostEntry {
                alias: "staging-api".to_owned(),
                hostname: Some("staging.example.internal".to_owned()),
                user: Some("ops".to_owned()),
                port: None,
                proxy_jump: None,
            },
            SshHostEntry {
                alias: "homelab-nas".to_owned(),
                hostname: Some("192.168.1.40".to_owned()),
                user: Some("admin".to_owned()),
                port: None,
                proxy_jump: None,
            },
        ],
        vec![SshTarget::new("prod-web")],
    );
    state.connect_server_edit.focused = true;
}

fn scene_remote_delete_banner(state: &mut AppState) {
    state.reset_for_scene(
        demo_remote_ssh_pane(),
        demo_left_pane(),
        PaneSide::Left,
        Some(PathBuf::from("/Users/demo")),
    );
    let target = RemotePath::new(SshTarget::new("prod-web"), "/var/log/syslog");
    state.pending_remote_delete = Some(RemoteDeletePrompt {
        source_pane: PaneSide::Left,
        targets: vec![target],
        display_names: vec!["syslog".to_owned()],
    });
}

fn scene_remote_transfer_progress(state: &mut AppState) {
    state.reset_for_scene(
        demo_remote_ssh_pane(),
        demo_left_pane(),
        PaneSide::Left,
        Some(PathBuf::from("/Users/demo")),
    );
    let mut batch = BatchProgress::single(TransferKind::Copy);
    batch.progress_visible = true;
    state.active_op = Some(ActiveOp::for_transfer(
        1,
        VecDeque::new(),
        batch,
        TransferItem {
            src: Location::ssh(SshTarget::new("prod-web"), "/var/log/syslog"),
            dst_dir: Location::local("/Users/demo/Projects/zeropane"),
        },
        TransferControl::new(),
        LiveOpProgress {
            kind: OpProgressKind::Copy,
            entry_name: "syslog".to_owned(),
            current_item: 1,
            total_items: 1,
            bytes_done: 1_537_679,
            bytes_total: Some(2_480_128),
            files_done: 0,
        },
    ));
}

fn scene_remote_quick_look(state: &mut AppState) {
    let host = SshTarget::new("prod-web");
    let base = RemotePath::new(host.clone(), "/srv/app");
    let deploy_rs = DirEntry::from_parts(
        "deploy.rs".to_owned(),
        base.join("deploy.rs"),
        EntryKind::File,
        Some(312_400),
        "just now".to_owned(),
    )
    .with_mode(Some(0o100_644));
    let entries = vec![
        DirEntry::parent_row(RemotePath::new(host, "/srv")),
        DirEntry::from_parts(
            "config".to_owned(),
            base.join("config"),
            EntryKind::Directory,
            None,
            "12m ago".to_owned(),
        )
        .with_mode(Some(0o040_755)),
        deploy_rs.clone(),
        DirEntry::from_parts(
            "README.md".to_owned(),
            base.join("README.md"),
            EntryKind::File,
            Some(4_280),
            "5m ago".to_owned(),
        )
        .with_mode(Some(0o100_644)),
        DirEntry::from_parts(
            "banner.png".to_owned(),
            base.join("banner.png"),
            EntryKind::File,
            Some(6_291_456),
            "2h ago".to_owned(),
        )
        .with_mode(Some(0o100_644)),
    ];
    let left_remote = PaneState::with_entries(Location::Ssh(base), entries, 2);
    state.reset_for_scene(
        left_remote,
        demo_left_pane(),
        PaneSide::Left,
        Some(PathBuf::from("/Users/demo")),
    );

    let source = concat!(
        "//! Bounded remote SFTP Quick Look preview (first 256 KiB shown).\n",
        "\n",
        "use std::time::Duration;\n",
        "\n",
        "pub struct ReleaseConfig {\n",
        "    pub host: &'static str,\n",
        "    pub max_preview_bytes: usize,\n",
        "    pub debounce: Duration,\n",
        "}\n",
        "\n",
        "pub fn default_config() -> ReleaseConfig {\n",
        "    ReleaseConfig {\n",
        "        host: \"prod-web\",\n",
        "        max_preview_bytes: 256 * 1024,\n",
        "        debounce: Duration::from_millis(150),\n",
        "    }\n",
        "}\n",
    );
    let lang = Lang::from_name("rust").unwrap_or(Lang::PLAIN);
    let highlighted = preview::highlight_text_source(source, lang, 312_400, true);
    state.preview = Some(PreviewState::ready(
        PaneSide::Right,
        &deploy_rs,
        "Remote Rust source file",
        PreviewContent::Text(highlighted),
    ));
}

fn scene_bookmarks_remote(state: &mut AppState) {
    state.reset_for_scene(
        demo_remote_ssh_pane(),
        demo_left_pane(),
        PaneSide::Left,
        Some(PathBuf::from("/Users/demo")),
    );
    state.bookmarks = vec![
        Location::local("/Users/demo/Projects/zeropane"),
        Location::ssh(SshTarget::new("gc-ts"), "/home/sim/work"),
        Location::ssh(
            SshTarget {
                host: "deploy-eu-central-1-prod-cluster-04.internal.example.com".to_owned(),
                user: Some("operations".to_owned()),
                port: Some(2222),
            },
            "/srv/deployments/microservices/billing/releases/current",
        ),
        Location::ssh(SshTarget::new("prod-web"), "/"),
    ];
    state.open_bookmarks_popover_with_items(vec![
        QuickAccessItem {
            kind: QuickAccessKind::Home,
            path: PathBuf::from("/Users/demo"),
        },
        QuickAccessItem {
            kind: QuickAccessKind::Desktop,
            path: PathBuf::from("/Users/demo/Desktop"),
        },
        QuickAccessItem {
            kind: QuickAccessKind::Documents,
            path: PathBuf::from("/Users/demo/Documents"),
        },
        QuickAccessItem {
            kind: QuickAccessKind::Downloads,
            path: PathBuf::from("/Users/demo/Downloads"),
        },
    ]);
    if let Some(pop) = state.bookmarks_popover.as_mut() {
        pop.selected = 5; // highlight the first remote SSH bookmark
    }
}

fn scene_zip_browsing(state: &mut AppState) {
    let archive = PathBuf::from("/Users/demo/Downloads/zeropane-v0.5.zip");
    let cwd = ZipPath::new(&archive, "src/ui");
    let entries = vec![
        DirEntry::parent_row(cwd.parent_location()),
        DirEntry::from_parts(
            "components".to_owned(),
            Location::Zip(cwd.join("components")),
            EntryKind::Directory,
            None,
            "2026-12-20".to_owned(),
        )
        .with_mode(Some(0o040_755)),
        DirEntry::from_parts(
            "mod.rs".to_owned(),
            Location::Zip(cwd.join("mod.rs")),
            EntryKind::File,
            Some(22_410),
            "2026-12-26".to_owned(),
        )
        .with_mode(Some(0o100_644)),
        DirEntry::from_parts(
            "overlays.rs".to_owned(),
            Location::Zip(cwd.join("overlays.rs")),
            EntryKind::File,
            Some(48_920),
            "2026-12-25".to_owned(),
        )
        .with_mode(Some(0o100_644)),
        DirEntry::from_parts(
            "pane.rs".to_owned(),
            Location::Zip(cwd.join("pane.rs")),
            EntryKind::File,
            Some(39_180),
            "2026-12-26".to_owned(),
        )
        .with_mode(Some(0o100_644)),
        DirEntry::from_parts(
            "preview.rs".to_owned(),
            Location::Zip(cwd.join("preview.rs")),
            EntryKind::File,
            Some(54_320),
            "2026-12-26".to_owned(),
        )
        .with_mode(Some(0o100_644)),
    ];

    let mut left_zip = PaneState::with_entries(Location::Zip(cwd), entries, 4);
    left_zip.record_history(&Location::Local(PathBuf::from("/Users/demo/Downloads")));
    state.reset_for_scene(
        left_zip,
        demo_left_pane(),
        PaneSide::Left,
        Some(PathBuf::from("/Users/demo")),
    );
}

fn scene_zip_preview(state: &mut AppState) {
    scene_zip_browsing(state);
    let Some(selected) = state.left.selected_entry().cloned() else {
        return;
    };
    let source = concat!(
        "//! Bounded in-memory Quick Look preview inside a read-only `.zip` archive.\n",
        "\n",
        "use std::fs::File;\n",
        "use rune_deflate::{Crc32, Decoder, Format};\n",
        "\n",
        "pub const MAX_PREVIEW_BYTES: usize = 256 * 1024;\n",
        "\n",
        "pub fn preview_summary(name: &str, uncompressed: u64) -> String {\n",
        "    format!(\"{name} ({uncompressed} bytes, streamed with zero temp files)\")\n",
        "}\n",
        "\n",
        "pub fn safe_mode(raw: u32) -> u32 {\n",
        "    // Strip setuid, setgid, and sticky bits on selective extraction.\n",
        "    raw & 0o777\n",
        "}\n",
    );
    let lang = Lang::from_name("rust").unwrap_or(Lang::PLAIN);
    let highlighted = preview::highlight_text_source(source, lang, 39_180, false);
    state.preview = Some(PreviewState::ready(
        PaneSide::Right,
        &selected,
        "Rust source file (ZIP)",
        PreviewContent::Text(highlighted),
    ));
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use rune::{App, AppSpec, Env};

    use super::*;
    use crate::ui;

    #[test]
    fn all_scenes_have_unique_names_and_render_headlessly() {
        assert!(!SCENES.is_empty(), "SCENES registry must not be empty");

        let mut seen = HashSet::with_capacity(SCENES.len());
        let spec = AppSpec::new(
            "zeropane",
            (1200.0, 760.0),
            || {
                AppState::new(
                    PathBuf::from("/Users/demo"),
                    Some(PathBuf::from("/Users/demo")),
                    None,
                )
            },
            ui::view,
        );
        let mut rt = App::new(spec).headless_runtime((1200.0, 760.0), Env::new(true, 1.0));

        for &(name, setup) in SCENES {
            assert!(!name.is_empty(), "scene name must not be empty");
            assert!(seen.insert(name), "duplicate scene name: {name}");

            setup(&mut rt.state);
            rt.frame(0.0);
        }

        rt.state.handle_window_close();
    }
}
