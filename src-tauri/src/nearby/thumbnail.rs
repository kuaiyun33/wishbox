//! 使用 macOS Quick Look 生成会话内的附件缩略图。

use std::path::Path;

use serde::Serialize;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Thumbnail {
    kind: &'static str,
    data: String,
    width: usize,
    height: usize,
}

#[cfg(target_os = "macos")]
pub async fn generate(path: &Path, name: &str) -> Option<Thumbnail> {
    use std::{sync::Mutex, time::Duration};

    use base64::{Engine, engine::general_purpose::STANDARD};
    use block2::RcBlock;
    use objc2::{AnyThread, rc::autoreleasepool, runtime::AnyObject};
    use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep};
    use objc2_core_foundation::CGSize;
    use objc2_core_graphics::CGImage;
    use objc2_foundation::{NSDictionary, NSError, NSString, NSURL};
    use objc2_quick_look_thumbnailing::{
        QLThumbnailGenerationRequest, QLThumbnailGenerationRequestRepresentationTypes,
        QLThumbnailGenerator, QLThumbnailRepresentation,
    };
    use objc2_uniform_type_identifiers::UTType;
    use tokio::sync::{Semaphore, oneshot};

    static GENERATORS: Semaphore = Semaphore::const_new(2);
    const MAX_PNG_BYTES: usize = 2 * 1024 * 1024;

    let extension = Path::new(name).extension()?.to_str()?.to_ascii_lowercase();
    let kind = match extension.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "heic" | "heif" | "tif" | "tiff" => {
            "image"
        }
        "mp4" | "m4v" | "mov" | "webm" | "mkv" | "avi" => "video",
        "pdf" => "pdf",
        "mp3" | "wav" | "aac" | "m4a" | "flac" | "aiff" => "audio",
        "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "odt" | "ods" | "odp" | "txt" | "md"
        | "csv" | "rtf" | "pages" | "numbers" | "key" => "document",
        _ => return None,
    };
    let permit = GENERATORS.acquire().await.ok()?;
    let (send, receive) = oneshot::channel();
    autoreleasepool(|_| {
        let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
        let callback_state = Mutex::new(Some((send, permit)));
        let completion = RcBlock::new(
            move |representation: *mut QLThumbnailRepresentation, _error: *mut NSError| {
                let Some((send, _permit)) = callback_state
                    .lock()
                    .ok()
                    .and_then(|mut state| state.take())
                else {
                    return;
                };
                let thumbnail = autoreleasepool(|_| {
                    // SAFETY: Quick Look owns the representation for the duration of this callback.
                    let representation = unsafe { representation.as_ref()? };
                    let image = unsafe { representation.CGImage() };
                    let width = CGImage::width(Some(&image));
                    let height = CGImage::height(Some(&image));
                    let rep = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), &image);
                    let options = NSDictionary::<NSString, AnyObject>::new();
                    let png = unsafe {
                        rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &options)
                    }?;
                    (png.len() <= MAX_PNG_BYTES).then(|| Thumbnail {
                        kind,
                        data: STANDARD.encode(png.to_vec()),
                        width,
                        height,
                    })
                });
                let _ = send.send(thumbnail);
            },
        );
        // SAFETY: The request owns its URL and Quick Look copies the completion block.
        // Use the shared file's original extension when the locally saved name was truncated.
        unsafe {
            let request =
                QLThumbnailGenerationRequest::initWithFileAtURL_size_scale_representationTypes(
                    QLThumbnailGenerationRequest::alloc(),
                    &url,
                    CGSize::new(300.0, 214.0),
                    2.0,
                    QLThumbnailGenerationRequestRepresentationTypes::Thumbnail,
                );
            if let Some(content_type) =
                UTType::typeWithFilenameExtension(&NSString::from_str(&extension))
            {
                request.setContentType(Some(&content_type));
            }
            QLThumbnailGenerator::sharedGenerator()
                .generateBestRepresentationForRequest_completionHandler(&request, &completion);
        }
    });
    tokio::time::timeout(Duration::from_secs(8), receive)
        .await
        .ok()?
        .ok()?
}

#[cfg(not(target_os = "macos"))]
pub async fn generate(_path: &Path, _name: &str) -> Option<Thumbnail> {
    None
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use base64::{Engine, engine::general_purpose::STANDARD};

    #[tokio::test]
    async fn thumbnail_uses_original_extension() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("download");
        std::fs::write(&path, include_bytes!("../../icons/128x128.png")).unwrap();

        let image = generate(&path, "shared.png").await.unwrap();
        assert_eq!(image.kind, "image");
        assert_eq!(image.width, image.height);
        assert!(image.width >= 128);
        assert!(
            STANDARD
                .decode(&image.data)
                .unwrap()
                .starts_with(b"\x89PNG\r\n\x1a\n")
        );
    }
}
