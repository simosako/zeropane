//! Isolated macOS FFI boundary for `QuickLookThumbnailing.framework` (`QLThumbnailGenerator`)
//! and `CoreGraphics` bitmap conversion.
//!
//! All other modules in zeropane remain strictly safe Rust under crate-wide `#![deny(unsafe_code)]`.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use block2::RcBlock;
use objc2::AnyThread;
use objc2::rc::{Retained, autoreleasepool};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGColorSpace, CGContext, CGImage, CGImageAlphaInfo,
    CGImageByteOrderInfo, CGInterpolationQuality, kCGColorSpaceSRGB,
};
use objc2_foundation::{NSError, NSString, NSURL};
use objc2_quick_look_thumbnailing::{
    QLThumbnailGenerationRequest, QLThumbnailGenerationRequestRepresentationTypes,
    QLThumbnailGenerator, QLThumbnailRepresentation, QLThumbnailRepresentationType,
};

/// Maximum display dimension (in logical points) requested from `QLThumbnailGenerator`.
pub const THUMBNAIL_MAX_PT: f64 = 960.0;

/// Target Retina display scale requested from `QLThumbnailGenerator`.
pub const THUMBNAIL_SCALE: f64 = 2.0;

/// Hard upper bound on rasterized output width or height in pixels (`960 pt × 2x`).
pub const THUMBNAIL_MAX_EDGE_PX: u32 = 1_920;

/// Maximum wall-clock wait for an out-of-process macOS Quick Look thumbnail response.
pub const THUMBNAIL_TIMEOUT: Duration = Duration::from_secs(3);

/// Straight-alpha sRGB RGBA8 thumbnail pixel buffer ready for `rune::ImageCache::rgba`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbnailPixels {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Wrapper allowing a retained `QLThumbnailGenerationRequest` to be cancelled from the UI thread.
struct SendRequest(Retained<QLThumbnailGenerationRequest>);

#[expect(
    unsafe_code,
    reason = "QLThumbnailGenerationRequest is transferred across threads solely for thread-safe QLThumbnailGenerator::cancelRequest: and release"
)]
// SAFETY: `QLThumbnailGenerationRequest` is an immutable request token once submitted to
// `QLThumbnailGenerator::sharedGenerator`, and Apple's `QuickLookThumbnailing` API supports
// calling `-[QLThumbnailGenerator cancelRequest:]` from any thread (including the UI thread).
// The inner `Retained` is guarded by a `Mutex` so it is never accessed concurrently.
unsafe impl Send for SendRequest {}

#[derive(Default)]
struct CancelSlot {
    cancelled: AtomicBool,
    in_flight: Mutex<Option<InFlightRequest>>,
}

struct InFlightRequest {
    request: SendRequest,
    wake_tx: mpsc::SyncSender<Option<ThumbnailPixels>>,
}

/// Cooperative cancellation handle for an active `QLThumbnailGenerator` request.
#[derive(Clone, Default)]
pub struct ThumbnailCancelHandle {
    inner: Arc<CancelSlot>,
}

impl std::fmt::Debug for ThumbnailCancelHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ThumbnailCancelHandle")
            .field("cancelled", &self.is_cancelled())
            .finish()
    }
}

impl ThumbnailCancelHandle {
    /// Creates a fresh uncancelled handle.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns `true` once [`Self::cancel`] has been called.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.inner.cancelled.load(Ordering::Acquire)
    }

    /// Marks the request cancelled, wakes any blocked worker thread immediately, and calls
    /// `QLThumbnailGenerator::sharedGenerator().cancelRequest:` if a request is in flight.
    pub fn cancel(&self) {
        self.inner.cancelled.store(true, Ordering::Release);
        let in_flight = self
            .inner
            .in_flight
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(in_flight) = in_flight {
            let _ = in_flight.wake_tx.try_send(None);
            cancel_ql_request(&in_flight.request.0);
        }
    }

    fn attach(
        &self,
        request: Retained<QLThumbnailGenerationRequest>,
        wake_tx: mpsc::SyncSender<Option<ThumbnailPixels>>,
    ) -> bool {
        let mut guard = self
            .inner
            .in_flight
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.inner.cancelled.load(Ordering::Acquire) {
            return false;
        }
        *guard = Some(InFlightRequest {
            request: SendRequest(request),
            wake_tx,
        });
        true
    }

    fn clear(&self) {
        *self
            .inner
            .in_flight
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    }
}

/// Requests a bounded, content-only macOS Quick Look thumbnail for `path` off the UI thread.
///
/// - Requests `QLThumbnailGenerationRequestRepresentationTypes::Thumbnail` exclusively (never
///   generic file-type icons) with `iconMode = false`.
/// - Returns `None` when pre-cancelled, when the path does not exist or is empty/unreadable,
///   when macOS cannot produce a real content thumbnail, on timeout, or on cancellation.
#[must_use]
pub fn generate_thumbnail(
    path: &Path,
    max_pt: f64,
    scale: f64,
    timeout: Duration,
    cancel: &ThumbnailCancelHandle,
) -> Option<ThumbnailPixels> {
    if cancel.is_cancelled()
        || !max_pt.is_finite()
        || max_pt <= 0.0
        || !scale.is_finite()
        || scale <= 0.0
    {
        return None;
    }

    // Fast pre-flight avoids an unnecessary XPC round-trip for missing, non-regular, or 0-byte files.
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() == 0 {
        return None;
    }

    let path_str = path.to_str()?;
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "max_pt and scale are validated positive finite values and clamped to THUMBNAIL_MAX_EDGE_PX"
    )]
    let max_edge_px = (max_pt * scale)
        .round()
        .clamp(1.0, f64::from(THUMBNAIL_MAX_EDGE_PX)) as u32;

    autoreleasepool(|_| {
        if cancel.is_cancelled() {
            return None;
        }

        let ns_path = NSString::from_str(path_str);
        let file_url = NSURL::fileURLWithPath_isDirectory(&ns_path, false);
        let size = CGSize::new(max_pt, max_pt);

        #[expect(
            unsafe_code,
            reason = "Construct and submit QLThumbnailGenerationRequest via QuickLookThumbnailing Objective-C API"
        )]
        let (generator, request) = {
            // SAFETY: `file_url` is a valid non-null `NSURL` created from `NSString`, `size` and
            // `scale` are validated positive finite values, and `Thumbnail` is a valid bitflag.
            let request = unsafe {
                QLThumbnailGenerationRequest::initWithFileAtURL_size_scale_representationTypes(
                    QLThumbnailGenerationRequest::alloc(),
                    &file_url,
                    size,
                    scale,
                    QLThumbnailGenerationRequestRepresentationTypes::Thumbnail,
                )
            };
            // SAFETY: `request` is a valid `QLThumbnailGenerationRequest`; setting `iconMode = false`
            // produces an undecorated content thumbnail without curled-corner chrome.
            unsafe { request.setIconMode(false) };
            // SAFETY: `sharedGenerator` returns the process-wide singleton `QLThumbnailGenerator`.
            let generator = unsafe { QLThumbnailGenerator::sharedGenerator() };
            (generator, request)
        };

        let (tx, rx) = mpsc::sync_channel::<Option<ThumbnailPixels>>(1);
        let cancel_slot = Arc::clone(&cancel.inner);
        let tx_block = tx.clone();

        let completion = RcBlock::new(
            move |repr_ptr: *mut QLThumbnailRepresentation, _err_ptr: *mut NSError| {
                let pixels = autoreleasepool(|_| {
                    if cancel_slot.cancelled.load(Ordering::Acquire) || repr_ptr.is_null() {
                        return None;
                    }
                    #[expect(
                        unsafe_code,
                        reason = "Dereference non-null QLThumbnailRepresentation passed by macOS completion handler"
                    )]
                    let cg_image = {
                        // SAFETY: `repr_ptr` was checked non-null and is guaranteed valid for the
                        // duration of the `QLThumbnailGenerator` completion callback.
                        let repr = unsafe { &*repr_ptr };
                        // SAFETY: `type` is a readonly property on `QLThumbnailRepresentation`.
                        let repr_type = unsafe { repr.r#type() };
                        if repr_type == QLThumbnailRepresentationType::Icon {
                            return None;
                        }
                        // SAFETY: `CGImage` returns a retained CoreGraphics image owned by `Retained`.
                        unsafe { repr.CGImage() }
                    };

                    if cancel_slot.cancelled.load(Ordering::Acquire) {
                        return None;
                    }
                    cgimage_to_rgba(&cg_image, max_edge_px)
                });
                let _ = tx_block.try_send(pixels);
            },
        );

        if !cancel.attach(request.clone(), tx) {
            return None;
        }

        #[expect(
            unsafe_code,
            reason = "Dispatch asynchronous Quick Look thumbnail generation on sharedGenerator"
        )]
        // SAFETY: `generator`, `request`, and heap-retained `completion` `RcBlock` are all valid;
        // `QLThumbnailGenerator` copies/retains the block until the completion handler finishes.
        unsafe {
            generator.generateBestRepresentationForRequest_completionHandler(&request, &completion);
        }

        if cancel.is_cancelled() {
            cancel_ql_request(&request);
            cancel.clear();
            return None;
        }

        let outcome = match rx.recv_timeout(timeout) {
            Ok(pixels) => {
                if cancel.is_cancelled() {
                    None
                } else {
                    pixels
                }
            }
            Err(_) => {
                cancel_ql_request(&request);
                None
            }
        };

        cancel.clear();
        outcome
    })
}

fn cancel_ql_request(request: &QLThumbnailGenerationRequest) {
    autoreleasepool(|_| {
        #[expect(
            unsafe_code,
            reason = "Cancel an in-flight QLThumbnailGenerationRequest via QLThumbnailGenerator::sharedGenerator"
        )]
        // SAFETY: `sharedGenerator` returns a valid singleton and `request` is a valid
        // `QLThumbnailGenerationRequest` previously created by this module.
        unsafe {
            let generator = QLThumbnailGenerator::sharedGenerator();
            generator.cancelRequest(request);
        }
    });
}

/// Computes aspect-preserving pixel dimensions clamped so `max(width, height) <= max_edge_px`.
#[must_use]
fn capped_dimensions(src_w: usize, src_h: usize, max_edge_px: u32) -> Option<(u32, u32)> {
    if src_w == 0 || src_h == 0 || max_edge_px == 0 {
        return None;
    }
    let max_edge = max_edge_px as usize;
    let longer = src_w.max(src_h);
    if longer <= max_edge {
        return Some((u32::try_from(src_w).ok()?, u32::try_from(src_h).ok()?));
    }

    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Thumbnail source dimensions are positive pixel sizes scaled into 1..=max_edge_px"
    )]
    let (dst_w, dst_h) = {
        let scale = f64::from(max_edge_px) / (longer as f64);
        let w = ((src_w as f64) * scale)
            .round()
            .clamp(1.0, f64::from(max_edge_px)) as u32;
        let h = ((src_h as f64) * scale)
            .round()
            .clamp(1.0, f64::from(max_edge_px)) as u32;
        (w, h)
    };
    Some((dst_w, dst_h))
}

/// Converts premultiplied RGBA8 pixels (from CoreGraphics) into straight-alpha RGBA8 in place.
fn unpremultiply_rgba_in_place(rgba: &mut [u8]) {
    for px in rgba.as_chunks_mut::<4>().0 {
        let a = px[3];
        if a == 0 {
            px[0] = 0;
            px[1] = 0;
            px[2] = 0;
        } else if a < 255 {
            let alpha = u16::from(a);
            let half = alpha / 2;
            px[0] = ((u16::from(px[0]) * 255 + half) / alpha).min(255) as u8;
            px[1] = ((u16::from(px[1]) * 255 + half) / alpha).min(255) as u8;
            px[2] = ((u16::from(px[2]) * 255 + half) / alpha).min(255) as u8;
        }
    }
}

/// Rasterizes `cg_image` into a bounded sRGB straight-alpha RGBA8 buffer.
fn cgimage_to_rgba(cg_image: &CGImage, max_edge_px: u32) -> Option<ThumbnailPixels> {
    let src_w = CGImage::width(Some(cg_image));
    let src_h = CGImage::height(Some(cg_image));
    let (dst_w, dst_h) = capped_dimensions(src_w, src_h, max_edge_px)?;

    let width = dst_w as usize;
    let height = dst_h as usize;
    let bytes_per_row = width.checked_mul(4)?;
    let byte_len = bytes_per_row.checked_mul(height)?;
    let mut rgba = vec![0u8; byte_len];

    #[expect(
        unsafe_code,
        reason = "Access kCGColorSpaceSRGB static and create CGBitmapContext over owned Vec<u8> backing buffer"
    )]
    let context = {
        // SAFETY: `kCGColorSpaceSRGB` is an immutable CoreGraphics constant CFString.
        let srgb_name = unsafe { kCGColorSpaceSRGB };
        let color_space =
            CGColorSpace::with_name(Some(srgb_name)).or_else(CGColorSpace::new_device_rgb)?;
        let bitmap_info =
            CGImageAlphaInfo::PremultipliedLast.0 | CGImageByteOrderInfo::Order32Big.0;

        // SAFETY: `rgba` is uniquely owned and has exact length `bytes_per_row * height` bytes;
        // the returned `CGContext` is dropped before `rgba` is mutated or returned.
        unsafe {
            CGBitmapContextCreate(
                rgba.as_mut_ptr().cast(),
                width,
                height,
                8,
                bytes_per_row,
                Some(&color_space),
                bitmap_info,
            )
        }?
    };

    CGContext::set_interpolation_quality(Some(&context), CGInterpolationQuality::High);
    CGContext::draw_image(
        Some(&context),
        CGRect::new(
            CGPoint::new(0.0, 0.0),
            CGSize::new(f64::from(dst_w), f64::from(dst_h)),
        ),
        Some(cg_image),
    );
    drop(context);

    unpremultiply_rgba_in_place(&mut rgba);
    Some(ThumbnailPixels {
        width: dst_w,
        height: dst_h,
        rgba,
    })
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::Duration;

    use super::{
        THUMBNAIL_MAX_EDGE_PX, THUMBNAIL_MAX_PT, THUMBNAIL_SCALE, THUMBNAIL_TIMEOUT,
        ThumbnailCancelHandle, capped_dimensions, generate_thumbnail, unpremultiply_rgba_in_place,
    };
    use crate::test_support::TestDir;

    #[test]
    fn unpremultiply_rgba_handles_transparent_semi_transparent_and_opaque_pixels() {
        let mut pixels = vec![
            // Fully transparent with dirty RGB channels -> zeroed cleanly
            42, 99, 200, 0, // Semi-transparent (50% alpha, straight ~(200, 100, 50))
            100, 50, 25, 128, // Fully opaque -> unchanged
            12, 34, 56, 255, // Premultiplied channel exceeding alpha -> clamped to 255
            200, 10, 0, 64,
        ];

        unpremultiply_rgba_in_place(&mut pixels);

        assert_eq!(&pixels[0..4], &[0, 0, 0, 0]);
        assert_eq!(pixels[4], 199);
        assert_eq!(pixels[5], 100);
        assert_eq!(pixels[6], 50);
        assert_eq!(pixels[7], 128);
        assert_eq!(&pixels[8..12], &[12, 34, 56, 255]);
        assert_eq!(pixels[12], 255);
        assert_eq!(pixels[15], 64);
    }

    #[test]
    fn capped_dimensions_preserves_small_sizes_and_scales_oversized_images() {
        assert_eq!(capped_dimensions(0, 100, THUMBNAIL_MAX_EDGE_PX), None);
        assert_eq!(capped_dimensions(100, 0, THUMBNAIL_MAX_EDGE_PX), None);
        assert_eq!(capped_dimensions(100, 100, 0), None);
        assert_eq!(
            capped_dimensions(640, 480, THUMBNAIL_MAX_EDGE_PX),
            Some((640, 480))
        );
        assert_eq!(
            capped_dimensions(3840, 2160, THUMBNAIL_MAX_EDGE_PX),
            Some((1920, 1080))
        );
        assert_eq!(
            capped_dimensions(2000, 4000, THUMBNAIL_MAX_EDGE_PX),
            Some((960, 1920))
        );
        // Extreme aspect ratio clamps the short side to at least 1 px.
        assert_eq!(capped_dimensions(100_000, 1, 1_920), Some((1_920, 1)));
    }

    #[test]
    fn generate_thumbnail_returns_none_when_pre_cancelled() {
        let dir = TestDir::new("ql-thumb-cancelled");
        let file = dir.join("sample.rtf");
        fs::write(&file, r"{\rtf1\ansi Hello zeropane}").expect("write rtf");

        let cancel = ThumbnailCancelHandle::new();
        cancel.cancel();
        assert!(cancel.is_cancelled());

        let result = generate_thumbnail(
            &file,
            THUMBNAIL_MAX_PT,
            THUMBNAIL_SCALE,
            THUMBNAIL_TIMEOUT,
            &cancel,
        );
        assert!(result.is_none());
    }

    #[test]
    fn generate_thumbnail_returns_none_for_missing_empty_and_directory_paths() {
        let dir = TestDir::new("ql-thumb-invalid");
        let missing = dir.join("does-not-exist.docx");
        let empty = dir.join("empty.docx");
        fs::write(&empty, b"").expect("write empty");

        let cancel = ThumbnailCancelHandle::new();
        assert!(
            generate_thumbnail(
                &missing,
                THUMBNAIL_MAX_PT,
                THUMBNAIL_SCALE,
                Duration::from_secs(1),
                &cancel,
            )
            .is_none()
        );
        assert!(
            generate_thumbnail(
                &empty,
                THUMBNAIL_MAX_PT,
                THUMBNAIL_SCALE,
                Duration::from_secs(1),
                &cancel,
            )
            .is_none()
        );
        assert!(
            generate_thumbnail(
                dir.path(),
                THUMBNAIL_MAX_PT,
                THUMBNAIL_SCALE,
                Duration::from_secs(1),
                &cancel,
            )
            .is_none()
        );
    }
}
