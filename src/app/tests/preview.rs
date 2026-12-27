use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use rune::{Key, Mods, PlayerState, Runtime};
use rune_highlights::Lang;
use rune_kit_core::diff::DiffMode;

use crate::fs::{DirEntry, EntryKind};
use crate::location::Location;
use crate::ops::{ConflictInfo, TransferKind};
use crate::pane::{PaneSide, PaneState};
use crate::preview::{
    self, MarkdownViewMode, MediaKind, MermaidViewMode, PdfPageStatus, PreviewContent,
    PreviewOutcome, PreviewPayload,
};
use crate::test_support::build_test_pdf;

use super::super::preview::is_allowed_external_url;
use super::super::*;
use super::{
    entry_index, fixture_state, real_dir_state, runtime_with_keys, runtime_with_view, send_key,
    temp_workspace, wait_for_image_ready,
};

#[test]
fn space_toggles_opposite_pane_preview_and_cursor_movement_updates_target() {
    let mut rt = runtime_with_keys(fixture_state());
    let right_cwd_before = rt.state.right.cwd.clone();
    let right_entries_before = rt.state.right.entries.len();

    // Left pane active -> Space opens preview in Right pane.
    send_key(&mut rt, Key::Text(" ".to_owned()), Mods::default());
    let preview = rt.state.preview.as_ref().expect("preview open");
    assert_eq!(preview.target_pane, PaneSide::Right);
    assert_eq!(preview.entry_name, "src");

    // Moving cursor down in Left pane updates preview target to Cargo.toml.
    send_key(&mut rt, Key::Down, Mods::default());
    let preview = rt.state.preview.as_ref().expect("preview stays open");
    assert_eq!(preview.target_pane, PaneSide::Right);
    assert_eq!(preview.entry_name, "Cargo.toml");

    // Pressing Space again closes preview and leaves Right pane intact.
    send_key(&mut rt, Key::Text(" ".to_owned()), Mods::default());
    assert!(rt.state.preview.is_none());
    assert_eq!(rt.state.right.cwd, right_cwd_before);
    assert_eq!(rt.state.right.entries.len(), right_entries_before);

    // Switch to Right pane -> Space opens preview in Left pane.
    send_key(&mut rt, Key::Tab, Mods::default());
    assert_eq!(rt.state.active, PaneSide::Right);
    send_key(&mut rt, Key::Text(" ".to_owned()), Mods::default());
    assert_eq!(
        rt.state.preview.as_ref().map(|p| p.target_pane),
        Some(PaneSide::Left)
    );

    // Escape closes Quick Look.
    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(rt.state.preview.is_none());
}

#[test]
fn tab_closes_quick_look_and_switches_active_pane() {
    let mut rt = runtime_with_keys(fixture_state());
    send_key(&mut rt, Key::Text(" ".to_owned()), Mods::default());
    assert_eq!(
        rt.state.preview.as_ref().map(|p| p.target_pane),
        Some(PaneSide::Right)
    );

    send_key(&mut rt, Key::Tab, Mods::default());
    assert!(rt.state.preview.is_none());
    assert_eq!(rt.state.active, PaneSide::Right);
}

#[test]
fn apply_preview_outcome_updates_matching_path_and_ignores_stale_outcome() {
    let mut rt = runtime_with_keys(fixture_state());
    send_key(&mut rt, Key::Down, Mods::default()); // select Cargo.toml
    send_key(&mut rt, Key::Text(" ".to_owned()), Mods::default());

    let stale = PreviewOutcome {
        path: Location::Local(PathBuf::from("/Users/demo/Projects/zeropane/other.rs")),
        kind_label: "Rust source file".to_owned(),
        file_size: Some(10),
        payload: PreviewPayload::Text(preview::highlight_text_source(
            "fn x() {}",
            Lang::PLAIN,
            9,
            false,
        )),
    };

    let mut applied_stale = true;
    rt.update(|state, tx| {
        applied_stale = state.apply_preview_outcome(stale, tx);
    });
    assert!(!applied_stale);

    let fresh = PreviewOutcome {
        path: Location::Local(PathBuf::from("/Users/demo/Projects/zeropane/Cargo.toml")),
        kind_label: "TOML configuration".to_owned(),
        file_size: Some(342),
        payload: PreviewPayload::Text(preview::highlight_text_source(
            "[package]\nname = \"zeropane\"\n",
            Lang::from_name("toml").unwrap_or(Lang::PLAIN),
            342,
            false,
        )),
    };

    let mut applied_fresh = false;
    rt.update(|state, tx| {
        applied_fresh = state.apply_preview_outcome(fresh, tx);
    });
    assert!(applied_fresh);
    assert!(matches!(
        rt.state.preview.as_ref().map(|p| &p.content),
        Some(PreviewContent::Text(_))
    ));
}

#[test]
fn apply_archive_preview_outcome_updates_subtitle_and_releases_on_switch_or_close() {
    use crate::preview::{ArchiveEntry, ArchivePreview};

    let mut state = fixture_state();
    let zip_path = PathBuf::from("/Users/demo/Projects/zeropane/release.zip");
    state.left = PaneState::with_entries(
        PathBuf::from("/Users/demo/Projects/zeropane"),
        vec![
            DirEntry::from_parts(
                "release.zip".to_owned(),
                zip_path.clone(),
                EntryKind::File,
                Some(4_096),
                "1m ago".to_owned(),
            ),
            DirEntry::from_parts(
                "README.md".to_owned(),
                PathBuf::from("/Users/demo/Projects/zeropane/README.md"),
                EntryKind::File,
                Some(512),
                "2m ago".to_owned(),
            ),
        ],
        0,
    );
    let mut rt = runtime_with_keys(state);

    // Open Quick Look on release.zip
    send_key(&mut rt, Key::Text(" ".to_owned()), Mods::default());
    assert_eq!(
        rt.state.preview.as_ref().map(|p| p.kind_label.as_str()),
        Some("ZIP archive")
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
                path: "docs/guide.md".to_owned(),
                is_dir: false,
                uncompressed_size: 8_192,
                compressed_size: 2_048,
                encrypted: false,
            },
        ],
        total_entries: 2,
        total_uncompressed: 8_192,
        total_compressed: 2_048,
        has_encrypted: false,
        truncated: false,
    };

    let outcome = PreviewOutcome {
        path: Location::Local(zip_path),
        kind_label: "ZIP archive".to_owned(),
        file_size: Some(4_096),
        payload: PreviewPayload::Archive(archive),
    };
    let mut applied = false;
    rt.update(|s, tx| {
        applied = s.apply_preview_outcome(outcome, tx);
    });
    assert!(applied);
    assert!(matches!(
        rt.state.preview.as_ref().map(|p| &p.content),
        Some(PreviewContent::Archive(_))
    ));
    assert_eq!(
        rt.state.preview.as_ref().map(PreviewState::subtitle),
        Some("4.1 KB • ZIP archive • 2 items".to_owned())
    );

    // Switching cursor replaces the archive payload with loading state for the new selection
    send_key(&mut rt, Key::Down, Mods::default());
    assert!(matches!(
        rt.state.preview.as_ref().map(|p| &p.content),
        Some(PreviewContent::Loading)
    ));

    // Closing Quick Look drops preview state completely
    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(rt.state.preview.is_none());
}

#[test]
fn is_allowed_external_url_allows_only_http_https_and_mailto() {
    assert!(is_allowed_external_url(
        "https://github.com/simosako/zeropane"
    ));
    assert!(is_allowed_external_url("HTTP://example.com/docs"));
    assert!(is_allowed_external_url("mailto:dev@example.com"));
    assert!(!is_allowed_external_url("javascript:alert(1)"));
    assert!(!is_allowed_external_url("file:///etc/passwd"));
    assert!(!is_allowed_external_url("#section"));
    assert!(!is_allowed_external_url("./local.md"));
    assert!(!is_allowed_external_url("https://"));
}

#[test]
fn markdown_preview_mode_toggle_lazy_source_and_unsafe_link_blocking() {
    use crate::preview::{MarkdownImageRef, MarkdownLoaded};
    use std::sync::Arc;

    let (_root, left, right) = temp_workspace("md-preview");
    let img_path = left.join("dot.png");
    // Write embedded valid PNG icon bytes so ImageCache decodes a real local image.
    std::fs::write(&img_path, crate::branding::APP_ICON_PNG).expect("write png");
    let md_path = left.join("README.md");
    std::fs::write(&md_path, "# Hello\n\n![dot](dot.png)\n").expect("write md");

    let mut rt = runtime_with_keys(real_dir_state(&left, &right));
    let md_idx = entry_index(&rt.state.left, "README.md");
    rt.state.left.select_index(md_idx);
    send_key(&mut rt, Key::Text(" ".to_owned()), Mods::default());

    let outcome = PreviewOutcome {
        path: Location::Local(md_path),
        kind_label: "Markdown document".to_owned(),
        file_size: Some(26),
        payload: PreviewPayload::Markdown(MarkdownLoaded {
            source: Arc::from("# Hello\n\n![dot](dot.png)\n"),
            total_bytes: 26,
            shown_bytes: 26,
            truncated: false,
            local_images: vec![MarkdownImageRef {
                raw_src: "dot.png".to_owned(),
                resolved_path: img_path,
            }],
        }),
    };

    let mut applied = false;
    rt.update(|s, tx| {
        applied = s.apply_preview_outcome(outcome, tx);
    });
    assert!(applied);

    // Wait for local image decode and confirm poll_image_readiness settles pending_images to 0.
    if let Some(PreviewContent::Markdown(md)) = rt.state.preview.as_ref().map(|p| &p.content) {
        assert_eq!(md.mode, MarkdownViewMode::Rendered);
        assert!(md.source_cache.is_none());
        assert_eq!(md.images.len(), 1);
        wait_for_image_ready(&md.images[0].1);
    } else {
        panic!("expected Markdown preview content");
    }
    let _ = rt.state.poll_image_readiness();
    match &rt.state.preview.as_ref().expect("preview").content {
        PreviewContent::Markdown(md) => assert_eq!(md.pending_images, 0),
        other => panic!("expected Markdown content, got {other:?}"),
    }
    assert!(!rt.state.poll_image_readiness());

    // Toggle to Source mode lazily builds syntax-highlighted cache
    let rev_before = rt.state.preview.as_ref().expect("preview").revision;
    rt.update(|s, tx| s.toggle_markdown_view_mode(tx));
    let p = rt.state.preview.as_ref().expect("preview after toggle");
    assert!(p.revision > rev_before);
    match &p.content {
        PreviewContent::Markdown(md) => {
            assert_eq!(md.mode, MarkdownViewMode::Source);
            assert!(md.source_cache.is_some());
        }
        other => panic!("expected Markdown content, got {other:?}"),
    }

    // Toggle back to Rendered mode
    rt.update(|s, tx| s.toggle_markdown_view_mode(tx));
    match &rt.state.preview.as_ref().expect("preview").content {
        PreviewContent::Markdown(md) => assert_eq!(md.mode, MarkdownViewMode::Rendered),
        other => panic!("expected Markdown content, got {other:?}"),
    }

    let mut blocked = true;
    rt.update(|s, tx| {
        s.status_notice = None;
        blocked = s.open_markdown_link("javascript:alert(1)", tx);
    });
    assert!(!blocked);
    assert!(rt.state.status_notice.is_none());

    // Close releases preview cleanly
    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(rt.state.preview.is_none());
}

#[test]
fn preview_wrap_toggle_persists_bumps_revision_and_respects_inline_edit_and_conflict() {
    let (root, left, right) = temp_workspace("preview-wrap-toggle");
    std::fs::write(left.join("notes.md"), "long line\n").expect("write notes");
    let state_file = root.join("state.conf");

    let mut state = real_dir_state(&left, &right);
    state.persistence_path = Some(state_file.clone());
    let mut rt = runtime_with_view(state);
    assert!(rt.state.preview_wrap, "preview wrap must default to true");

    // Open Quick Look on notes.md.
    let _ = rt.state.left.select_index(1);
    rt.update(|s, tx| s.toggle_preview(tx));
    rt.frame(0.0);
    let rev_before = rt.state.preview.as_ref().expect("preview open").revision;

    // Option+Z toggles wrap off, bumps preview revision, and persists to state.conf.
    let alt_mods = Mods::ALT;
    send_key(&mut rt, Key::Text("z".into()), alt_mods);
    assert!(!rt.state.preview_wrap);
    assert_eq!(
        rt.state.preview.as_ref().expect("preview open").revision,
        rev_before + 1
    );
    assert!(!state_store::load_from_path(&state_file).preview_wrap);

    // Option+Z again toggles wrap back on and persists true.
    send_key(&mut rt, Key::Text("z".into()), alt_mods);
    assert!(rt.state.preview_wrap);
    assert!(state_store::load_from_path(&state_file).preview_wrap);

    // Pending conflict banner suppresses toggle cleanly.
    rt.state.pending_conflict = Some(ConflictPrompt::single(ConflictInfo {
        kind: TransferKind::Copy,
        src: Location::Local(left.join("notes.md")),
        dst_dir: Location::Local(right),
        target_name: "notes.md".to_owned(),
        allow_overwrite: true,
    }));
    send_key(&mut rt, Key::Text("z".into()), alt_mods);
    assert!(rt.state.preview_wrap);
    rt.state.pending_conflict = None;

    // Inline path-jump focus lets text editing retain priority over Option+Z.
    rt.update(|s, tx| s.open_path_jump(tx));
    rt.frame(0.0);
    send_key(&mut rt, Key::Text("z".into()), alt_mods);
    assert!(
        rt.state.preview_wrap,
        "Option+Z must not toggle preview wrap while an inline text field has focus"
    );
}

#[test]
fn pdf_preview_paginates_clamps_discards_stale_and_respects_focus_guards() {
    let (_root, left, right) = temp_workspace("pdf-preview-pagination");
    let pdf_path = left.join("manual.pdf");
    std::fs::write(&pdf_path, build_test_pdf(3)).expect("write 3-page pdf");

    let mut rt = runtime_with_view(real_dir_state(&left, &right));

    // Select manual.pdf (index 1 after `..`) and open Quick Look.
    let _ = rt.state.left.select_index(1);
    rt.update(|s, tx| s.toggle_preview(tx));
    let outcome = preview::load_preview(&pdf_path, EntryKind::File, None, SystemTime::now());
    rt.update(|s, tx| {
        assert!(s.apply_preview_outcome(outcome, tx));
    });

    let doc = match &rt.state.preview.as_ref().expect("preview open").content {
        PreviewContent::Pdf(pdf) => {
            assert_eq!(pdf.page_count, 3);
            assert_eq!(pdf.page_index, 0);
            let img = pdf.image.as_ref().expect("page 0 image");
            wait_for_image_ready(img);
            pdf.doc.clone().expect("pdf doc handle")
        }
        other => panic!("expected Pdf preview, got {other:?}"),
    };
    assert!(
        rt.state
            .preview
            .as_ref()
            .expect("preview")
            .subtitle()
            .contains("3 pages")
    );

    // Poll settles page 0 to Ready, and a subsequent poll returns false (0 idle redraws).
    let _ = rt.state.poll_image_readiness();
    assert!(matches!(
        &rt.state.preview.as_ref().expect("preview").content,
        PreviewContent::Pdf(pdf) if matches!(pdf.status, PdfPageStatus::Ready(_))
    ));
    assert!(!rt.state.poll_image_readiness());

    // Left arrow at page 0 clamps cleanly without changing page_index.
    send_key(&mut rt, Key::Left, Mods::default());
    assert!(matches!(
        &rt.state.preview.as_ref().expect("preview").content,
        PreviewContent::Pdf(pdf) if pdf.page_index == 0
    ));

    // Right arrow steps to page 1 and drops previous page image while loading.
    send_key(&mut rt, Key::Right, Mods::default());
    assert!(matches!(
        &rt.state.preview.as_ref().expect("preview").content,
        PreviewContent::Pdf(pdf) if pdf.page_index == 1 && pdf.status == PdfPageStatus::Loading && pdf.image.is_none()
    ));

    // Stale page outcomes (wrong page index or wrong path) are discarded without needing
    // expensive CoreGraphics rasterization.
    let stale_index = crate::preview::PdfPageOutcome {
        path: pdf_path.clone(),
        page_index: 0,
        result: Err("stale".to_owned()),
    };
    let stale_path = crate::preview::PdfPageOutcome {
        path: left.join("other.pdf"),
        page_index: 1,
        result: Err("stale".to_owned()),
    };
    rt.update(|s, tx| {
        assert!(!s.apply_pdf_page_outcome(stale_index, tx));
        assert!(!s.apply_pdf_page_outcome(stale_path, tx));
    });

    // Matching page 1 outcome applies cleanly and settles.
    let fresh_page1 = preview::rasterize_pdf_page(pdf_path, &doc, 1);
    rt.update(|s, tx| {
        assert!(s.apply_pdf_page_outcome(fresh_page1, tx));
    });
    if let PreviewContent::Pdf(pdf) = &rt.state.preview.as_ref().expect("preview").content {
        wait_for_image_ready(pdf.image.as_ref().expect("page 1 image"));
    }
    let _ = rt.state.poll_image_readiness();
    assert!(matches!(
        &rt.state.preview.as_ref().expect("preview").content,
        PreviewContent::Pdf(pdf) if matches!(pdf.status, PdfPageStatus::Ready(_))
    ));
    assert!(!rt.state.poll_image_readiness());

    // Inline text focus prevents ArrowLeft/ArrowRight from turning PDF pages.
    rt.update(|s, tx| s.open_path_jump(tx));
    rt.frame(0.0);
    send_key(&mut rt, Key::Right, Mods::default());
    assert!(matches!(
        &rt.state.preview.as_ref().expect("preview").content,
        PreviewContent::Pdf(pdf) if pdf.page_index == 1
    ));
    rt.update(|s, tx| s.cancel_path_jump(tx));
    rt.frame(0.0);

    // Bookmarks popover also shields ArrowRight from turning PDF pages.
    rt.update(|s, tx| {
        let _ = s.toggle_bookmarks_popover(tx);
    });
    send_key(&mut rt, Key::Right, Mods::default());
    assert!(matches!(
        &rt.state.preview.as_ref().expect("preview").content,
        PreviewContent::Pdf(pdf) if pdf.page_index == 1
    ));
    rt.state.close_bookmarks_popover();

    // Step to last page (2) and confirm upper clamp.
    send_key(&mut rt, Key::Right, Mods::default());
    send_key(&mut rt, Key::Right, Mods::default());
    assert!(matches!(
        &rt.state.preview.as_ref().expect("preview").content,
        PreviewContent::Pdf(pdf) if pdf.page_index == 2
    ));

    // Closing Quick Look releases the PDF preview payload.
    rt.update(|s, tx| s.close_preview(tx));
    assert!(rt.state.preview.is_none());
}

#[test]
fn mermaid_preview_toggles_rendered_and_lazy_source_modes() {
    let (_root, left, right) = temp_workspace("mermaid-app");
    let mmd_path = left.join("diagram.mmd");
    std::fs::write(&mmd_path, "flowchart LR\n  A --> B\n").expect("write mmd");

    let mut rt = runtime_with_keys(real_dir_state(&left, &right));
    let mmd_idx = entry_index(&rt.state.left, "diagram.mmd");
    let _ = rt.state.left.select_index(mmd_idx);
    rt.update(|s, tx| s.toggle_preview(tx));
    let mmd_outcome = preview::load_preview(&mmd_path, EntryKind::File, None, SystemTime::now());
    rt.update(|s, tx| assert!(s.apply_preview_outcome(mmd_outcome, tx)));
    assert!(matches!(
        &rt.state.preview.as_ref().expect("preview").content,
        PreviewContent::Mermaid(m) if m.mode == MermaidViewMode::Rendered && m.source_cache.is_none()
    ));

    rt.update(|s, tx| s.toggle_mermaid_view_mode(tx));
    assert!(matches!(
        &rt.state.preview.as_ref().expect("preview").content,
        PreviewContent::Mermaid(m) if m.mode == MermaidViewMode::Source && m.source_cache.is_some()
    ));

    rt.update(|s, tx| s.toggle_mermaid_view_mode(tx));
    assert!(matches!(
        &rt.state.preview.as_ref().expect("preview").content,
        PreviewContent::Mermaid(m) if m.mode == MermaidViewMode::Rendered
    ));
}

#[test]
fn diff_and_ansi_log_previews_sync_wrap_toggle_mode_and_clear_buffers() {
    let (_root, left, right) = temp_workspace("diff-ansi-app");
    let diff_path = left.join("fix.diff");
    let log_path = left.join("build.log");
    std::fs::write(
        &diff_path,
        concat!(
            "diff --git a/src/a.rs b/src/a.rs\n",
            "--- a/src/a.rs\n",
            "+++ b/src/a.rs\n",
            "@@ -1,2 +1,3 @@\n",
            " fn a() {\n",
            "-    old();\n",
            "+    new1();\n",
            "+    new2();\n",
            " }\n",
        ),
    )
    .expect("write diff");
    std::fs::write(&log_path, "\x1b[32mPASS\x1b[0m a\n\x1b[31mFAIL\x1b[0m b\n").expect("write log");

    let mut rt = runtime_with_keys(real_dir_state(&left, &right));

    // 1. Diff: applies files into diff_preview_state, toggles Unified <-> Split, syncs Wrap.
    let diff_idx = entry_index(&rt.state.left, "fix.diff");
    let _ = rt.state.left.select_index(diff_idx);
    rt.update(|s, tx| s.toggle_preview(tx));
    let diff_outcome = preview::load_preview(&diff_path, EntryKind::File, None, SystemTime::now());
    rt.update(|s, tx| assert!(s.apply_preview_outcome(diff_outcome, tx)));
    assert_eq!(rt.state.diff_preview_state.files().len(), 1);
    assert_eq!(rt.state.diff_preview_state.mode(), DiffMode::Unified);
    assert!(rt.state.diff_preview_state.wrap());
    assert!(
        rt.state
            .preview
            .as_ref()
            .expect("preview")
            .subtitle()
            .contains("1 file • +2 −1")
    );

    rt.update(|s, tx| s.toggle_diff_view_mode(tx));
    assert_eq!(rt.state.diff_preview_state.mode(), DiffMode::Split);
    assert!(matches!(
        &rt.state.preview.as_ref().expect("preview").content,
        PreviewContent::Diff(d) if d.mode == DiffMode::Split
    ));

    rt.update(|s, tx| s.toggle_preview_wrap(tx));
    assert!(!rt.state.preview_wrap);
    assert!(!rt.state.diff_preview_state.wrap());

    // 2. Switching to ANSI log clears stale diff_preview_state and populates ansi_log_state.
    let log_idx = entry_index(&rt.state.left, "build.log");
    let _ = rt.state.left.select_index(log_idx);
    rt.update(|s, tx| s.refresh_preview_for_active(tx));
    assert!(
        rt.state.diff_preview_state.files().is_empty(),
        "refresh_preview_for_active must clear stale DiffState"
    );
    let log_outcome = preview::load_preview(&log_path, EntryKind::File, None, SystemTime::now());
    rt.update(|s, tx| assert!(s.apply_preview_outcome(log_outcome, tx)));
    assert_eq!(rt.state.ansi_log_state.line_count(), 2);
    assert!(matches!(
        &rt.state.preview.as_ref().expect("preview").content,
        PreviewContent::AnsiLog(_)
    ));

    // 3. Closing Quick Look clears both buffers cleanly.
    rt.update(|s, tx| s.close_preview(tx));
    assert!(rt.state.preview.is_none());
    assert!(rt.state.ansi_log_state.is_empty());
    assert!(rt.state.diff_preview_state.files().is_empty());
}

#[test]
fn media_preview_lifecycle_controls_polling_and_keyboard_guards() {
    let (_root, left, right) = temp_workspace("media-preview");
    let wav_path = left.join("track.wav");
    // 10-second 8 kHz mono PCM WAV (160 KB) for deterministic real AVFoundation probing/playback.
    std::fs::write(&wav_path, preview::synth_pcm_wav_bytes(8_000, 80_000)).expect("write test wav");

    let mut rt = runtime_with_view(real_dir_state(&left, &right));
    let wav_idx = entry_index(&rt.state.left, "track.wav");
    let _ = rt.state.left.select_index(wav_idx);

    // Open Quick Look and apply off-thread probe outcome synchronously without racing
    // the debounced background preview loader.
    rt.update(|s, tx| {
        s.toggle_preview(tx);
        s.preview_loader.cancel();
        let _ = s.preview_loader.take();
    });
    let outcome = preview::load_preview(&wav_path, EntryKind::File, None, SystemTime::now());
    rt.update(|s, tx| {
        assert!(s.apply_preview_outcome(outcome, tx));
    });
    rt.frame(0.0);

    // Starts paused (zero autoplay) and unmuted for audio.
    assert!(rt.state.has_media_preview());
    let cloned_player = match &rt.state.preview.as_ref().expect("preview").content {
        PreviewContent::Media(media) => {
            assert_eq!(media.kind, MediaKind::Audio);
            assert!(!media.is_playing(), "media preview must start paused");
            assert!(!media.is_muted(), "audio preview must start unmuted");
            media.player.clone().expect("live player")
        }
        other => panic!("expected Media preview, got {other:?}"),
    };

    // Wait for AVFoundation's initial Loading -> Ready transition, absorb that one-time
    // observation, and confirm subsequent paused polls produce zero state changes.
    crate::test_support::wait_until(
        Duration::from_secs(2),
        "AVFoundation player to leave Loading state",
        || !matches!(cloned_player.state(), PlayerState::Loading),
    );
    rt.update(|s, tx| {
        let _ = s.poll(0.0, tx);
        assert!(!s.poll(0.0, tx));
    });

    // Shift+Space toggles Play and Pause without closing Quick Look.
    let shift_mods = Mods {
        shift: true,
        ..Default::default()
    };
    send_key(&mut rt, Key::Text(" ".into()), shift_mods);
    assert!(rt.state.preview.is_some());
    assert!(cloned_player.is_playing());
    send_key(&mut rt, Key::Text(" ".into()), shift_mods);
    assert!(!cloned_player.is_playing());

    // Unmodified ArrowRight / ArrowLeft seek ±5s and clamp at [0, duration].
    send_key(&mut rt, Key::Right, Mods::default());
    assert!((cloned_player.time() - 5.0).abs() < 0.25);
    send_key(&mut rt, Key::Right, Mods::default());
    send_key(&mut rt, Key::Right, Mods::default());
    let dur = cloned_player.duration().unwrap_or(10.0);
    assert!((cloned_player.time() - dur).abs() < 0.25);
    send_key(&mut rt, Key::Left, Mods::default());
    assert!((cloned_player.time() - (dur - 5.0)).abs() < 0.25);
    send_key(&mut rt, Key::Left, Mods::default());
    send_key(&mut rt, Key::Left, Mods::default());
    assert!(cloned_player.time() <= 0.1);

    // Scrub drag (done=false) tracks scrub_target; commit (done=true) clears it and seeks.
    rt.update(|s, tx| {
        assert!(s.media_scrub(3.2, false, tx));
    });
    assert!(matches!(
        &rt.state.preview.as_ref().expect("preview").content,
        PreviewContent::Media(m) if m.scrub_target == Some(3.2)
    ));
    rt.update(|s, tx| {
        assert!(s.media_scrub(3.2, true, tx));
    });
    assert!(matches!(
        &rt.state.preview.as_ref().expect("preview").content,
        PreviewContent::Media(m) if m.scrub_target.is_none()
    ));
    assert!((cloned_player.time() - 3.2).abs() < 0.25);

    // Mute toggles audio output cleanly.
    rt.update(|s, tx| {
        assert!(s.media_toggle_mute(tx));
    });
    assert!(cloned_player.muted());
    rt.update(|s, tx| {
        assert!(s.media_toggle_mute(tx));
    });
    assert!(!cloned_player.muted());

    // Inline editor focus guards ArrowRight and Shift+Space from hijacking text input.
    rt.update(|s, tx| s.open_path_jump(tx));
    rt.frame(0.0);
    let time_before_guard = cloned_player.time();
    send_key(&mut rt, Key::Right, Mods::default());
    send_key(&mut rt, Key::Text(" ".into()), shift_mods);
    assert!(!cloned_player.is_playing());
    assert!((cloned_player.time() - time_before_guard).abs() < 0.1);
    rt.update(|s, tx| s.cancel_path_jump(tx));
    rt.frame(0.0);

    // Bookmarks popover guards ArrowRight and Shift+Space.
    rt.update(|s, tx| {
        let _ = s.toggle_bookmarks_popover(tx);
    });
    send_key(&mut rt, Key::Right, Mods::default());
    send_key(&mut rt, Key::Text(" ".into()), shift_mods);
    assert!(!cloned_player.is_playing());
    assert!((cloned_player.time() - time_before_guard).abs() < 0.1);
    rt.state.close_bookmarks_popover();

    // Start playback, then press unmodified Space -> closes Quick Look and pauses player immediately.
    send_key(&mut rt, Key::Text(" ".into()), shift_mods);
    assert!(cloned_player.is_playing());
    send_key(&mut rt, Key::Text(" ".into()), Mods::default());
    assert!(rt.state.preview.is_none());
    assert!(
        !cloned_player.is_playing(),
        "closing Quick Look must immediately pause the active Player"
    );
}

#[test]
fn ql_thumbnail_progressive_upgrade_stale_discard_and_none_retention() {
    use crate::macos_ql_thumb::ThumbnailPixels;
    use crate::preview::{DirSizeDisplay, ImageStatus, MetadataPreview};

    let base = PathBuf::from("/Users/demo/Documents");
    let docx_path = base.join("report.docx");
    let dmg_path = base.join("installer.dmg");
    let mut state = fixture_state();
    state.left = PaneState::with_entries(
        base.clone(),
        vec![
            DirEntry::from_parts(
                "report.docx".to_owned(),
                docx_path.clone(),
                EntryKind::File,
                Some(24_000),
                "1m ago".to_owned(),
            ),
            DirEntry::from_parts(
                "installer.dmg".to_owned(),
                dmg_path.clone(),
                EntryKind::File,
                Some(4_800_000),
                "2d ago".to_owned(),
            ),
        ],
        0,
    );
    let mut rt = runtime_with_keys(state);

    let make_docx_outcome = || {
        PreviewOutcome {
        path: Location::Local(docx_path.clone()),
        kind_label: "Word document".to_owned(),
        file_size: Some(24_000),
        payload: PreviewPayload::Metadata(MetadataPreview {
            kind_label: "Word document".to_owned(),
            size_label: "24.0 KB (24000 bytes)".to_owned(),
            packed_label: None,
            dir_size: DirSizeDisplay::None,
            modified_label: "1m ago".to_owned(),
            permissions_label: "rw-r--r-- (0644)".to_owned(),
            item_count_label: None,
            display_path: "~/Documents/report.docx".to_owned(),
            note: Some(
                "Preview for this file type is not yet supported — press Return to open with the default macOS app."
                    .to_owned(),
            ),
            thumbnail_eligible: true,
            thumbnail: None,
        }),
    }
    };

    // 1. Open Quick Look and apply eligible metadata outcome -> metadata renders immediately + job starts.
    send_key(&mut rt, Key::Text(" ".to_owned()), Mods::default());
    rt.update(|s, tx| {
        assert!(s.apply_preview_outcome(make_docx_outcome(), tx));
    });
    assert!(matches!(
        rt.state.preview.as_ref().map(|p| &p.content),
        Some(PreviewContent::Metadata(meta)) if meta.thumbnail.is_none()
    ));
    let job_gen = rt
        .state
        .preview_thumbnail_job
        .as_ref()
        .expect("thumbnail job started")
        .generation;

    // 2. Stale generation or wrong path outcomes are discarded without clearing the active job.
    let synthetic_pixels = ThumbnailPixels {
        width: 4,
        height: 4,
        rgba: vec![200u8; 4 * 4 * 4],
    };
    let stale_gen = ThumbnailOutcome {
        path: docx_path.clone(),
        generation: job_gen + 99,
        pixels: Some(synthetic_pixels.clone()),
    };
    let stale_path = ThumbnailOutcome {
        path: base.join("other.docx"),
        generation: job_gen,
        pixels: Some(synthetic_pixels.clone()),
    };
    rt.update(|s, tx| {
        assert!(!s.apply_thumbnail_outcome(stale_gen, tx));
        assert!(!s.apply_thumbnail_outcome(stale_path, tx));
    });
    assert!(rt.state.preview_thumbnail_job.is_some());
    assert!(matches!(
        rt.state.preview.as_ref().map(|p| &p.content),
        Some(PreviewContent::Metadata(meta)) if meta.thumbnail.is_none()
    ));

    // 3. Matching outcome upgrades metadata preview progressively and settles with zero idle redraws.
    let fresh = ThumbnailOutcome {
        path: docx_path.clone(),
        generation: job_gen,
        pixels: Some(synthetic_pixels),
    };
    rt.update(|s, tx| {
        assert!(s.apply_thumbnail_outcome(fresh, tx));
    });
    assert!(rt.state.preview_thumbnail_job.is_none());
    match &rt.state.preview.as_ref().expect("preview").content {
        PreviewContent::Metadata(meta) => {
            let thumb = meta.thumbnail.as_ref().expect("thumbnail attached");
            wait_for_image_ready(&thumb.image);
        }
        other => panic!("expected Metadata with thumbnail, got {other:?}"),
    }
    let _ = rt.state.poll_image_readiness();
    assert!(matches!(
        &rt.state.preview.as_ref().expect("preview").content,
        PreviewContent::Metadata(meta)
            if matches!(meta.thumbnail.as_ref().map(|t| &t.status), Some(ImageStatus::Ready([4, 4])))
    ));
    assert!(
        !rt.state.poll_image_readiness(),
        "settled thumbnail must produce zero idle redraws"
    );

    // 4. `pixels: None` retains clean metadata card without bumping revision or flickering.
    rt.update(|s, tx| {
        assert!(s.apply_preview_outcome(make_docx_outcome(), tx));
    });
    let rev_before = rt.state.preview.as_ref().expect("preview").revision;
    let none_gen = rt
        .state
        .preview_thumbnail_job
        .as_ref()
        .expect("thumbnail job")
        .generation;
    rt.update(|s, tx| {
        assert!(!s.apply_thumbnail_outcome(
            ThumbnailOutcome {
                path: docx_path.clone(),
                generation: none_gen,
                pixels: None,
            },
            tx,
        ));
    });
    assert!(rt.state.preview_thumbnail_job.is_none());
    assert_eq!(
        rt.state.preview.as_ref().expect("preview").revision,
        rev_before
    );
    assert!(matches!(
        &rt.state.preview.as_ref().expect("preview").content,
        PreviewContent::Metadata(meta) if meta.thumbnail.is_none()
    ));

    // 5. Ineligible (skip-listed) metadata files never spawn a thumbnail job.
    send_key(&mut rt, Key::Down, Mods::default()); // select installer.dmg
    let dmg_outcome = PreviewOutcome {
        path: Location::Local(dmg_path),
        kind_label: "macOS Disk Image".to_owned(),
        file_size: Some(4_800_000),
        payload: PreviewPayload::Metadata(MetadataPreview {
            kind_label: "macOS Disk Image".to_owned(),
            size_label: "4.8 MB (4800000 bytes)".to_owned(),
            packed_label: None,
            dir_size: DirSizeDisplay::None,
            modified_label: "2d ago".to_owned(),
            permissions_label: "rw-r--r-- (0644)".to_owned(),
            item_count_label: None,
            display_path: "~/Documents/installer.dmg".to_owned(),
            note: None,
            thumbnail_eligible: false,
            thumbnail: None,
        }),
    };
    rt.update(|s, tx| {
        assert!(s.apply_preview_outcome(dmg_outcome, tx));
    });
    assert!(
        rt.state.preview_thumbnail_job.is_none(),
        "skip-listed files must not start a thumbnail job"
    );
}

#[test]
fn ql_thumbnail_cancellation_across_cursor_pane_nav_refresh_close_and_standby() {
    use crate::macos_ql_thumb::ThumbnailPixels;
    use crate::preview::{DirSizeDisplay, MetadataPreview};

    let base = PathBuf::from("/Users/demo/Documents");
    let docx_path = base.join("report.docx");
    let other_path = base.join("notes.txt");
    let sub_dir = base.join("Archive");

    let build_state = || {
        let mut state = fixture_state();
        state.left = PaneState::with_entries(
            base.clone(),
            vec![
                DirEntry::from_parts(
                    "report.docx".to_owned(),
                    docx_path.clone(),
                    EntryKind::File,
                    Some(12_000),
                    "1m ago".to_owned(),
                ),
                DirEntry::from_parts(
                    "notes.txt".to_owned(),
                    other_path.clone(),
                    EntryKind::File,
                    Some(128),
                    "1m ago".to_owned(),
                ),
                DirEntry::from_parts(
                    "Archive".to_owned(),
                    sub_dir.clone(),
                    EntryKind::Directory,
                    None,
                    "2m ago".to_owned(),
                ),
            ],
            0,
        );
        state
    };

    let start_eligible_preview = |rt: &mut Runtime<AppState>| {
        rt.state.left.select_index(0);
        if rt.state.preview.is_none() {
            send_key(rt, Key::Text(" ".to_owned()), Mods::default());
        } else {
            rt.update(|s, tx| s.refresh_preview_for_active(tx));
        }
        let outcome = PreviewOutcome {
            path: Location::Local(docx_path.clone()),
            kind_label: "Word document".to_owned(),
            file_size: Some(12_000),
            payload: PreviewPayload::Metadata(MetadataPreview {
                kind_label: "Word document".to_owned(),
                size_label: "12.0 KB (12000 bytes)".to_owned(),
                packed_label: None,
                dir_size: DirSizeDisplay::None,
                modified_label: "1m ago".to_owned(),
                permissions_label: "rw-r--r-- (0644)".to_owned(),
                item_count_label: None,
                display_path: "~/Documents/report.docx".to_owned(),
                note: None,
                thumbnail_eligible: true,
                thumbnail: None,
            }),
        };
        rt.update(|s, tx| {
            assert!(s.apply_preview_outcome(outcome, tx));
        });
        let job = rt
            .state
            .preview_thumbnail_job
            .as_ref()
            .expect("thumbnail job active");
        (job.generation, job.cancel.clone())
    };

    let mut rt = runtime_with_keys(build_state());

    // 1. Moving cursor cancels active thumbnail job and rejects late results.
    let (gen1, cancel1) = start_eligible_preview(&mut rt);
    send_key(&mut rt, Key::Down, Mods::default());
    assert!(cancel1.is_cancelled());
    assert!(rt.state.preview_thumbnail_job.is_none());
    rt.update(|s, tx| {
        assert!(!s.apply_thumbnail_outcome(
            ThumbnailOutcome {
                path: docx_path.clone(),
                generation: gen1,
                pixels: Some(ThumbnailPixels {
                    width: 2,
                    height: 2,
                    rgba: vec![255u8; 16],
                }),
            },
            tx,
        ));
    });

    // 2. Refresh cancels active thumbnail job.
    let (_gen2, cancel2) = start_eligible_preview(&mut rt);
    rt.update(|s, tx| s.refresh_preview_for_active(tx));
    assert!(cancel2.is_cancelled());
    assert!(rt.state.preview_thumbnail_job.is_none());

    // 3. Navigating directory cancels active thumbnail job.
    let (_gen3, cancel3) = start_eligible_preview(&mut rt);
    rt.state
        .navigate_pane(PaneSide::Left, sub_dir.clone(), None);
    assert!(cancel3.is_cancelled());
    assert!(rt.state.preview_thumbnail_job.is_none());

    // 4. Switching panes (`Tab`) cancels active thumbnail job and closes preview.
    let mut rt = runtime_with_keys(build_state());
    let (_gen4, cancel4) = start_eligible_preview(&mut rt);
    send_key(&mut rt, Key::Tab, Mods::default());
    assert!(cancel4.is_cancelled());
    assert!(rt.state.preview_thumbnail_job.is_none());
    assert!(rt.state.preview.is_none());

    // 5. Closing Quick Look (`Escape`) cancels active thumbnail job and leaves zero idle redraws.
    let mut rt = runtime_with_keys(build_state());
    let (_gen5, cancel5) = start_eligible_preview(&mut rt);
    send_key(&mut rt, Key::Escape, Mods::default());
    assert!(cancel5.is_cancelled());
    assert!(rt.state.preview_thumbnail_job.is_none());
    assert!(rt.state.preview.is_none());
    let mut idle_changed = true;
    rt.update(|s, tx| {
        idle_changed = s.poll(0.0, tx);
    });
    assert!(!idle_changed);

    // 6. Entering `⌘W` standby (`handle_window_close`) cancels active job and drops preview/thumbnail.
    let mut rt = runtime_with_keys(build_state());
    let (_gen6, cancel6) = start_eligible_preview(&mut rt);
    rt.state.handle_window_close();
    assert!(rt.state.window_closed);
    assert!(cancel6.is_cancelled());
    assert!(rt.state.preview_thumbnail_job.is_none());
    assert!(rt.state.preview.is_none());
    let mut standby_changed = true;
    rt.update(|s, tx| {
        standby_changed = s.poll(0.0, tx);
    });
    assert!(!standby_changed);
}

#[test]
fn remote_in_memory_image_bytes_decode_raster_svg_and_fallback_on_corrupt_bytes() {
    use crate::location::SshTarget;
    use crate::preview::{ImageStatus, build_remote_metadata};
    use std::sync::Arc;

    let host = SshTarget::new("img-host");
    let png_loc = Location::ssh(host.clone(), "/srv/icon.png");
    let svg_loc = Location::ssh(host.clone(), "/srv/logo.svg");
    let bad_loc = Location::ssh(host.clone(), "/srv/corrupt.png");

    let png_entry = DirEntry::from_parts(
        "icon.png".to_owned(),
        png_loc.clone(),
        EntryKind::File,
        Some(crate::branding::APP_ICON_PNG.len() as u64),
        "1m ago".to_owned(),
    );
    let svg_bytes = br##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="8"><rect width="16" height="8" fill="#0af"/></svg>"##;
    let svg_entry = DirEntry::from_parts(
        "logo.svg".to_owned(),
        svg_loc.clone(),
        EntryKind::File,
        Some(svg_bytes.len() as u64),
        "1m ago".to_owned(),
    );
    let bad_entry = DirEntry::from_parts(
        "corrupt.png".to_owned(),
        bad_loc.clone(),
        EntryKind::File,
        Some(12),
        "1m ago".to_owned(),
    );

    let mut state = fixture_state();
    state.left = PaneState::with_entries(
        crate::location::RemotePath::new(host, "/srv"),
        vec![png_entry.clone(), svg_entry.clone(), bad_entry.clone()],
        0,
    );
    let mut rt = runtime_with_keys(state);

    // 1. Valid PNG bytes decode in memory with zero temp files and settle to zero idle redraws.
    send_key(&mut rt, Key::Text(" ".to_owned()), Mods::default());
    let png_outcome = PreviewOutcome {
        path: png_loc,
        kind_label: "Remote PNG image".to_owned(),
        file_size: png_entry.size_bytes,
        payload: PreviewPayload::StartImageBytes {
            bytes: Arc::from(crate::branding::APP_ICON_PNG),
            is_svg: false,
            fallback_meta: build_remote_metadata(&png_entry, None, png_entry.size_bytes, None),
        },
    };
    rt.update(|s, tx| assert!(s.apply_preview_outcome(png_outcome, tx)));
    if let Some(PreviewContent::Image(img)) = rt.state.preview.as_ref().map(|p| &p.content) {
        wait_for_image_ready(&img.image);
    } else {
        panic!("expected Image preview for remote PNG");
    }
    let _ = rt.state.poll_image_readiness();
    assert!(matches!(
        rt.state.preview.as_ref().map(|p| &p.content),
        Some(PreviewContent::Image(img)) if matches!(img.status, ImageStatus::Ready([w, h]) if w > 0 && h > 0)
    ));
    assert!(!rt.state.poll_image_readiness());

    // 2. Valid SVG bytes decode in memory cleanly.
    rt.state.left.select_index(1);
    rt.update(|s, tx| s.refresh_preview_for_active(tx));
    let svg_outcome = PreviewOutcome {
        path: svg_loc,
        kind_label: "Remote SVG vector image".to_owned(),
        file_size: svg_entry.size_bytes,
        payload: PreviewPayload::StartImageBytes {
            bytes: Arc::from(&svg_bytes[..]),
            is_svg: true,
            fallback_meta: build_remote_metadata(&svg_entry, None, svg_entry.size_bytes, None),
        },
    };
    rt.update(|s, tx| assert!(s.apply_preview_outcome(svg_outcome, tx)));
    if let Some(PreviewContent::Image(img)) = rt.state.preview.as_ref().map(|p| &p.content) {
        wait_for_image_ready(&img.image);
    } else {
        panic!("expected Image preview for remote SVG");
    }
    let _ = rt.state.poll_image_readiness();
    assert!(matches!(
        rt.state.preview.as_ref().map(|p| &p.content),
        Some(PreviewContent::Image(img)) if matches!(img.status, ImageStatus::Ready([w, h]) if w > 0 && h > 0)
    ));

    // 3. Corrupt image bytes transition cleanly to ImageStatus::Error (metadata fallback).
    rt.state.left.select_index(2);
    rt.update(|s, tx| s.refresh_preview_for_active(tx));
    let bad_outcome = PreviewOutcome {
        path: bad_loc,
        kind_label: "Remote PNG image".to_owned(),
        file_size: bad_entry.size_bytes,
        payload: PreviewPayload::StartImageBytes {
            bytes: Arc::from(&b"not-a-valid-png"[..]),
            is_svg: false,
            fallback_meta: build_remote_metadata(&bad_entry, None, bad_entry.size_bytes, None),
        },
    };
    rt.update(|s, tx| assert!(s.apply_preview_outcome(bad_outcome, tx)));
    if let Some(PreviewContent::Image(img)) = rt.state.preview.as_ref().map(|p| &p.content) {
        let start = std::time::Instant::now();
        while !img.image.is_ready()
            && img.image.error().is_none()
            && start.elapsed() < Duration::from_secs(2)
        {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
    let _ = rt.state.poll_image_readiness();
    assert!(matches!(
        rt.state.preview.as_ref().map(|p| &p.content),
        Some(PreviewContent::Image(img)) if matches!(img.status, ImageStatus::Error(_))
    ));
}
