//! Off-UI-thread image handoff, CoreGraphics PDF rasterization, and AVFoundation media probing.

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use rune::{PdfPreview, PdfPreviewError, probe_media};

use crate::fs::{self as zfs, EntryKind};

use super::{
    MediaKind, MediaLoaded, PDF_PREVIEW_MAX_BYTES, PDF_PREVIEW_MAX_EDGE_PX, PdfLoaded,
    PdfPageOutcome, PreviewOutcome, PreviewPayload, format_read_error, load_file_metadata,
};

/// Synthesizes a valid minimal 16-bit mono PCM WAV buffer in memory (used by headless scenes and tests).
#[cfg(any(test, feature = "devtools"))]
#[must_use]
pub fn synth_pcm_wav_bytes(sample_rate: u32, frame_count: usize) -> Vec<u8> {
    let data_len = u32::try_from(frame_count.saturating_mul(2)).unwrap_or(u32::MAX);
    let riff_size = 36u32.saturating_add(data_len);
    let byte_rate = sample_rate.saturating_mul(2);
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes()); // PCM fmt chunk size
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM format
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes()); // block align
    out.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    out.resize(44 + data_len as usize, 0);
    out
}

pub(super) fn load_image_handoff(
    path: &Path,
    kind_label: &'static str,
    home_dir: Option<&Path>,
    now: SystemTime,
) -> PreviewOutcome {
    match load_file_metadata(
        path,
        EntryKind::File,
        kind_label,
        home_dir,
        now,
        None,
        false,
    ) {
        Ok((fallback_meta, file_size)) => {
            if file_size.is_some_and(|len| len > super::LOCAL_IMAGE_PREVIEW_MAX_BYTES) {
                return PreviewOutcome::metadata_fallback(
                    path,
                    kind_label,
                    file_size,
                    fallback_meta,
                    format!(
                        "Image exceeds Quick Look size limit ({}) — press Return to open with the default macOS app.",
                        crate::fs::format_bytes(super::LOCAL_IMAGE_PREVIEW_MAX_BYTES),
                    ),
                );
            }
            PreviewOutcome::new(
                path,
                kind_label,
                file_size,
                PreviewPayload::StartImage { fallback_meta },
            )
        }
        Err(err) => PreviewOutcome::error(path, kind_label, None, err),
    }
}

/// Probes a local media file off the UI thread via AVFoundation (`rune::probe_media`) without
/// creating a `Player`, falling back to structured metadata on unreadable, corrupt, or zero-track files.
#[must_use]
pub(super) fn load_media_preview(
    path: &Path,
    kind_label: &'static str,
    home_dir: Option<&Path>,
    now: SystemTime,
) -> PreviewOutcome {
    let (fallback_meta, file_size) = match load_file_metadata(
        path,
        EntryKind::File,
        kind_label,
        home_dir,
        now,
        None,
        false,
    ) {
        Ok(res) => res,
        Err(err) => return PreviewOutcome::error(path, kind_label, None, err),
    };

    match probe_media(path) {
        Ok(info) => {
            let kind = if info.natural_size.is_some() {
                MediaKind::Video
            } else if info.has_sound {
                MediaKind::Audio
            } else {
                return PreviewOutcome::metadata_fallback(
                    path,
                    kind_label,
                    file_size,
                    fallback_meta,
                    "Unable to preview media: file contains no playable video or audio track."
                        .to_owned(),
                );
            };

            PreviewOutcome::new(
                path,
                kind_label,
                file_size,
                PreviewPayload::Media(Box::new(MediaLoaded {
                    kind,
                    duration: info.duration,
                    natural_size: info.natural_size,
                    has_sound: info.has_sound,
                    fallback_meta,
                })),
            )
        }
        Err(err) => PreviewOutcome::metadata_fallback(
            path,
            kind_label,
            file_size,
            fallback_meta,
            format!("Unable to preview media: {err}"),
        ),
    }
}

/// Opens a bounded PDF file off the UI thread and rasterizes its first page for Quick Look.
#[must_use]
pub(super) fn load_pdf_preview(
    path: &Path,
    kind_label: &'static str,
    home_dir: Option<&Path>,
    now: SystemTime,
) -> PreviewOutcome {
    load_pdf_preview_with_limit(path, kind_label, home_dir, now, PDF_PREVIEW_MAX_BYTES)
}

pub(super) fn load_pdf_preview_with_limit(
    path: &Path,
    kind_label: &'static str,
    home_dir: Option<&Path>,
    now: SystemTime,
    max_bytes: usize,
) -> PreviewOutcome {
    let (fallback_meta, file_size) = match load_file_metadata(
        path,
        EntryKind::File,
        kind_label,
        home_dir,
        now,
        None,
        false,
    ) {
        Ok(res) => res,
        Err(err) => return PreviewOutcome::error(path, kind_label, None, err),
    };

    if super::is_non_regular_special_file(path) {
        return PreviewOutcome::metadata_fallback(
            path,
            kind_label,
            file_size,
            fallback_meta,
            "Special files (pipes, sockets, or devices) cannot be previewed.".to_owned(),
        );
    }

    if file_size.is_some_and(|len| len > max_bytes as u64) {
        return PreviewOutcome::metadata_fallback(
            path,
            kind_label,
            file_size,
            fallback_meta,
            pdf_size_limit_note(max_bytes),
        );
    }

    let file = match File::open(path) {
        Ok(file) => file,
        Err(err) => {
            return PreviewOutcome::error(path, kind_label, None, format_read_error(path, &err));
        }
    };
    let mut bytes = Vec::with_capacity(
        file_size
            .and_then(|len| usize::try_from(len).ok())
            .unwrap_or(0)
            .min(max_bytes),
    );
    if let Err(err) = file
        .take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut bytes)
    {
        return PreviewOutcome::error(path, kind_label, None, format_read_error(path, &err));
    }

    if bytes.len() > max_bytes {
        let reported_size = file_size
            .filter(|&len| len > max_bytes as u64)
            .or(Some(bytes.len() as u64));
        return PreviewOutcome::metadata_fallback(
            path,
            kind_label,
            reported_size,
            fallback_meta,
            pdf_size_limit_note(max_bytes),
        );
    }

    let doc = match PdfPreview::open(Arc::from(bytes)) {
        Ok(doc) => Arc::new(doc),
        Err(err) => {
            return PreviewOutcome::metadata_fallback(
                path,
                kind_label,
                file_size,
                fallback_meta,
                pdf_error_note(&err),
            );
        }
    };

    let page_count = doc.page_count();
    if page_count == 0 {
        return PreviewOutcome::metadata_fallback(
            path,
            kind_label,
            file_size,
            fallback_meta,
            pdf_error_note(&PdfPreviewError::InvalidPdf),
        );
    }

    let page_image = match doc.rasterize(0, PDF_PREVIEW_MAX_EDGE_PX) {
        Ok(img) => img,
        Err(err) => {
            return PreviewOutcome::metadata_fallback(
                path,
                kind_label,
                file_size,
                fallback_meta,
                pdf_error_note(&err),
            );
        }
    };

    PreviewOutcome::new(
        path,
        kind_label,
        file_size,
        PreviewPayload::Pdf(Box::new(PdfLoaded {
            doc,
            page_count,
            page_index: 0,
            page_image,
            fallback_meta,
        })),
    )
}

/// Rasterizes a single zero-based PDF page off the UI thread for on-demand pagination.
#[must_use]
pub fn rasterize_pdf_page(path: PathBuf, doc: &PdfPreview, page_index: usize) -> PdfPageOutcome {
    let result = doc
        .rasterize(page_index, PDF_PREVIEW_MAX_EDGE_PX)
        .map_err(|err| err.to_string());
    PdfPageOutcome {
        path,
        page_index,
        result,
    }
}

fn pdf_size_limit_note(max_bytes: usize) -> String {
    if max_bytes == PDF_PREVIEW_MAX_BYTES {
        "PDF exceeds the 64 MiB quick preview limit — press Return to open with the default macOS app."
            .to_owned()
    } else {
        format!(
            "PDF exceeds the {} quick preview limit — press Return to open with the default macOS app.",
            zfs::format_bytes(max_bytes as u64)
        )
    }
}

fn pdf_error_note(err: &PdfPreviewError) -> String {
    match err {
        PdfPreviewError::TooLarge => pdf_size_limit_note(PDF_PREVIEW_MAX_BYTES),
        PdfPreviewError::InvalidPdf => {
            "PDF is password-protected, empty, or malformed — press Return to open with the default macOS app."
                .to_owned()
        }
        PdfPreviewError::Unsupported => {
            "PDF preview is unavailable on this target — press Return to open with the default macOS app."
                .to_owned()
        }
        PdfPreviewError::InvalidDimensions
        | PdfPreviewError::PageOutOfRange
        | PdfPreviewError::RenderFailed => {
            "Unable to render PDF page — press Return to open with the default macOS app."
                .to_owned()
        }
        _ => format!(
            "Unable to preview PDF ({err}) — press Return to open with the default macOS app."
        ),
    }
}
