//! macOS native OCR backend powered by Apple `Vision` (`VNRecognizeTextRequest`).

use std::ffi::{CStr, CString, c_char, c_void};
use std::path::Path;
use std::ptr;

use objc2::encode::{Encode, Encoding, RefEncode};
use objc2::msg_send;
use objc2::rc::{Allocated, Retained, autoreleasepool};
use objc2::runtime::{AnyClass, AnyObject};

use super::{NativeOcrError, OcrLineBlock, OcrPageOutput, decode_image_rgba_for_ocr};

const MAX_MACOS_VISION_DIM: u32 = 8192;
/// `VNRequestTextRecognitionLevelAccurate = 0`
const VN_REQUEST_TEXT_RECOGNITION_LEVEL_ACCURATE: isize = 0;
/// `kCGImageAlphaPremultipliedLast (1) | kCGBitmapByteOrder32Big (2 << 12)`
const CG_BITMAP_INFO_RGBA8_PREMULTIPLIED: u32 = 1 | (2 << 12);
const CG_RENDERING_INTENT_DEFAULT: i32 = 0;

#[cfg(target_pointer_width = "32")]
type CGFloat = f32;
#[cfg(target_pointer_width = "64")]
type CGFloat = f64;

#[repr(C)]
#[derive(Copy, Clone, Debug)]
struct CGPoint {
    x: CGFloat,
    y: CGFloat,
}

unsafe impl Encode for CGPoint {
    const ENCODING: Encoding = Encoding::Struct("CGPoint", &[CGFloat::ENCODING, CGFloat::ENCODING]);
}

#[repr(C)]
#[derive(Copy, Clone, Debug)]
struct CGSize {
    width: CGFloat,
    height: CGFloat,
}

unsafe impl Encode for CGSize {
    const ENCODING: Encoding = Encoding::Struct("CGSize", &[CGFloat::ENCODING, CGFloat::ENCODING]);
}

#[repr(C)]
#[derive(Copy, Clone, Debug)]
struct CGRect {
    origin: CGPoint,
    size: CGSize,
}

unsafe impl Encode for CGRect {
    const ENCODING: Encoding = Encoding::Struct("CGRect", &[CGPoint::ENCODING, CGSize::ENCODING]);
}

#[repr(C)]
struct CGColorSpace {
    _priv: [u8; 0],
}

#[repr(C)]
struct CGDataProvider {
    _priv: [u8; 0],
}

#[repr(C)]
struct CGImage {
    _priv: [u8; 0],
}

unsafe impl RefEncode for CGImage {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("CGImage", &[]));
}

#[link(name = "Vision", kind = "framework")]
unsafe extern "C" {}

#[link(name = "Foundation", kind = "framework")]
unsafe extern "C" {}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGColorSpaceCreateDeviceRGB() -> *mut CGColorSpace;
    fn CGColorSpaceRelease(space: *mut CGColorSpace);
    fn CGDataProviderCreateWithData(
        info: *mut c_void,
        data: *const c_void,
        size: usize,
        release_data: Option<unsafe extern "C" fn(*mut c_void, *const c_void, usize)>,
    ) -> *mut CGDataProvider;
    fn CGDataProviderRelease(provider: *mut CGDataProvider);
    fn CGImageCreate(
        width: usize,
        height: usize,
        bits_per_component: usize,
        bits_per_pixel: usize,
        bytes_per_row: usize,
        space: *mut CGColorSpace,
        bitmap_info: u32,
        provider: *mut CGDataProvider,
        decode: *const CGFloat,
        should_interpolate: bool,
        intent: i32,
    ) -> *mut CGImage;
    fn CGImageRelease(image: *mut CGImage);
}

struct OwnedCgImage(*mut CGImage);

impl Drop for OwnedCgImage {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                CGImageRelease(self.0);
            }
        }
    }
}

fn create_cg_image(rgba_bytes: &[u8], width: u32, height: u32) -> Result<OwnedCgImage, NativeOcrError> {
    let w = width as usize;
    let h = height as usize;
    let bytes_per_row = w.checked_mul(4).ok_or_else(|| {
        NativeOcrError::DecodeFailed("RGBA row stride overflow while creating CGImage".to_string())
    })?;
    let expected_len = bytes_per_row.checked_mul(h).ok_or_else(|| {
        NativeOcrError::DecodeFailed("RGBA buffer size overflow while creating CGImage".to_string())
    })?;
    if rgba_bytes.len() < expected_len {
        return Err(NativeOcrError::DecodeFailed(
            "Decoded RGBA buffer shorter than expected dimensions".to_string(),
        ));
    }

    unsafe {
        let color_space = CGColorSpaceCreateDeviceRGB();
        if color_space.is_null() {
            return Err(NativeOcrError::EngineFailed(
                "CGColorSpaceCreateDeviceRGB returned null".to_string(),
            ));
        }

        let provider = CGDataProviderCreateWithData(
            ptr::null_mut(),
            rgba_bytes.as_ptr().cast::<c_void>(),
            expected_len,
            None,
        );
        if provider.is_null() {
            CGColorSpaceRelease(color_space);
            return Err(NativeOcrError::EngineFailed(
                "CGDataProviderCreateWithData returned null".to_string(),
            ));
        }

        let cg_img = CGImageCreate(
            w,
            h,
            8,
            32,
            bytes_per_row,
            color_space,
            CG_BITMAP_INFO_RGBA8_PREMULTIPLIED,
            provider,
            ptr::null(),
            true,
            CG_RENDERING_INTENT_DEFAULT,
        );

        CGDataProviderRelease(provider);
        CGColorSpaceRelease(color_space);

        if cg_img.is_null() {
            return Err(NativeOcrError::EngineFailed(
                "CGImageCreate returned null".to_string(),
            ));
        }
        Ok(OwnedCgImage(cg_img))
    }
}

unsafe fn make_nsstring(s: &str) -> Result<Retained<AnyObject>, NativeOcrError> {
    let cls = AnyClass::get(c"NSString").ok_or_else(|| {
        NativeOcrError::BackendUnavailable("Objective-C NSString class unavailable".to_string())
    })?;
    let c_str = CString::new(s).map_err(|_| {
        NativeOcrError::EngineFailed("Interior NUL byte in Objective-C string".to_string())
    })?;
    let obj: Option<Retained<AnyObject>> =
        unsafe { msg_send![cls, stringWithUTF8String: c_str.as_ptr()] };
    obj.ok_or_else(|| NativeOcrError::EngineFailed("NSString creation returned nil".to_string()))
}

unsafe fn nsstring_to_rust(obj: &AnyObject) -> String {
    let ptr: *const c_char = unsafe { msg_send![obj, UTF8String] };
    if ptr.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(ptr) }
            .to_string_lossy()
            .into_owned()
    }
}

unsafe fn make_nsarray(items: &[&AnyObject]) -> Result<Retained<AnyObject>, NativeOcrError> {
    let cls = AnyClass::get(c"NSArray").ok_or_else(|| {
        NativeOcrError::BackendUnavailable("Objective-C NSArray class unavailable".to_string())
    })?;
    let ptrs: Vec<*const AnyObject> = items.iter().map(|o| ptr::from_ref(*o)).collect();
    let arr: Option<Retained<AnyObject>> =
        unsafe { msg_send![cls, arrayWithObjects: ptrs.as_ptr(), count: ptrs.len()] };
    arr.ok_or_else(|| NativeOcrError::EngineFailed("NSArray creation returned nil".to_string()))
}

pub(super) fn is_native_ocr_available() -> bool {
    AnyClass::get(c"VNRecognizeTextRequest").is_some()
        && AnyClass::get(c"VNImageRequestHandler").is_some()
}

pub(super) fn recognize_image_native(
    path: &Path,
    page: u32,
) -> Result<OcrPageOutput, NativeOcrError> {
    let decoded = decode_image_rgba_for_ocr(path, Some(MAX_MACOS_VISION_DIM))?;

    let req_cls = AnyClass::get(c"VNRecognizeTextRequest").ok_or_else(|| {
        NativeOcrError::BackendUnavailable(
            "Apple Vision framework VNRecognizeTextRequest is unavailable on this macOS version"
                .to_string(),
        )
    })?;
    let handler_cls = AnyClass::get(c"VNImageRequestHandler").ok_or_else(|| {
        NativeOcrError::BackendUnavailable(
            "Apple Vision framework VNImageRequestHandler is unavailable on this macOS version"
                .to_string(),
        )
    })?;
    let dict_cls = AnyClass::get(c"NSDictionary").ok_or_else(|| {
        NativeOcrError::BackendUnavailable("Objective-C NSDictionary unavailable".to_string())
    })?;

    // Hold `decoded.rgba_bytes` alive for the entire lifetime of `cg_image` & Vision request.
    let cg_image = create_cg_image(&decoded.rgba_bytes, decoded.width, decoded.height)?;
    let orig_w = decoded.orig_width as f64;
    let orig_h = decoded.orig_height as f64;

    autoreleasepool(|_| unsafe {
        let req_alloc: Allocated<AnyObject> = msg_send![req_cls, alloc];
        let request: Option<Retained<AnyObject>> = msg_send![req_alloc, init];
        let request = request.ok_or_else(|| {
            NativeOcrError::EngineFailed("VNRecognizeTextRequest init returned nil".to_string())
        })?;

        let _: () = msg_send![
            &request,
            setRecognitionLevel: VN_REQUEST_TEXT_RECOGNITION_LEVEL_ACCURATE
        ];
        let _: () = msg_send![&request, setUsesLanguageCorrection: true];

        let zh_hans = make_nsstring("zh-Hans")?;
        let zh_hant = make_nsstring("zh-Hant")?;
        let en_us = make_nsstring("en-US")?;
        let langs_arr = make_nsarray(&[&zh_hans, &zh_hant, &en_us])?;
        let _: () = msg_send![&request, setRecognitionLanguages: &*langs_arr];

        let empty_opts: Option<Retained<AnyObject>> = msg_send![dict_cls, dictionary];
        let empty_opts = empty_opts.ok_or_else(|| {
            NativeOcrError::EngineFailed("NSDictionary::dictionary returned nil".to_string())
        })?;

        let cg_ptr: *const CGImage = cg_image.0.cast_const();
        let handler_alloc: Allocated<AnyObject> = msg_send![handler_cls, alloc];
        let handler: Option<Retained<AnyObject>> =
            msg_send![handler_alloc, initWithCGImage: cg_ptr, options: &*empty_opts];
        let handler = handler.ok_or_else(|| {
            NativeOcrError::EngineFailed(
                "VNImageRequestHandler initWithCGImage:options: returned nil".to_string(),
            )
        })?;

        let req_arr = make_nsarray(&[&request])?;
        let mut ns_err: Option<Retained<AnyObject>> = None;
        let ok: bool =
            msg_send![&handler, performRequests: &*req_arr, error: &mut ns_err];
        if !ok {
            let err_desc = if let Some(ref err_obj) = ns_err {
                let desc: Option<Retained<AnyObject>> =
                    msg_send![err_obj, localizedDescription];
                desc.map(|d| nsstring_to_rust(&d))
                    .unwrap_or_else(|| "unknown Vision error".to_string())
            } else {
                "unknown Vision error".to_string()
            };
            return Err(NativeOcrError::EngineFailed(format!(
                "Vision performRequests failed: {err_desc}"
            )));
        }

        let results: Option<Retained<AnyObject>> = msg_send![&request, results];
        let mut blocks: Vec<OcrLineBlock> = Vec::new();

        if let Some(ref results_arr) = results {
            let count: usize = msg_send![results_arr, count];
            blocks.reserve(count);

            for idx in 0..count {
                let obs: Option<Retained<AnyObject>> =
                    msg_send![results_arr, objectAtIndex: idx];
                let Some(ref obs_obj) = obs else {
                    continue;
                };
                let top_cands: Option<Retained<AnyObject>> =
                    msg_send![obs_obj, topCandidates: 1usize];
                let Some(ref cands_arr) = top_cands else {
                    continue;
                };
                let cand: Option<Retained<AnyObject>> = msg_send![cands_arr, firstObject];
                let Some(ref cand_obj) = cand else {
                    continue;
                };

                let text_ns: Option<Retained<AnyObject>> = msg_send![cand_obj, string];
                let text = text_ns
                    .map(|s| nsstring_to_rust(&s))
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                if text.is_empty() {
                    continue;
                }

                let conf_f32: f32 = msg_send![cand_obj, confidence];
                let confidence = f64::from(conf_f32).clamp(0.0, 1.0);

                // Vision normalized coordinates use bottom-left origin in [0, 1].
                let rect: CGRect = msg_send![obs_obj, boundingBox];
                let nx = rect.origin.x as f64;
                let ny = rect.origin.y as f64;
                let nw = (rect.size.width as f64).max(0.0);
                let nh = (rect.size.height as f64).max(0.0);

                let x0 = (nx * orig_w).clamp(0.0, orig_w);
                let y0 = ((1.0 - ny - nh) * orig_h).clamp(0.0, orig_h);
                let x1 = ((nx + nw) * orig_w)
                    .clamp(0.0, orig_w)
                    .max((x0 + 1.0).min(orig_w));
                let y1 = ((1.0 - ny) * orig_h)
                    .clamp(0.0, orig_h)
                    .max((y0 + 1.0).min(orig_h));

                blocks.push(OcrLineBlock {
                    text,
                    bbox: [x0, y0, x1, y1],
                    confidence: if confidence > 0.0 { confidence } else { 0.9 },
                });
            }
        }

        // Sort top-to-bottom, left-to-right for natural document reading order.
        blocks.sort_by(|a, b| {
            let ay = (a.bbox[1] / 6.0).round();
            let by = (b.bbox[1] / 6.0).round();
            ay.total_cmp(&by).then_with(|| a.bbox[0].total_cmp(&b.bbox[0]))
        });

        let full_text = blocks
            .iter()
            .map(|b| b.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");

        drop(cg_image);

        Ok(OcrPageOutput {
            page,
            text: full_text,
            blocks,
            backend: "macos_vision",
        })
    })
}
