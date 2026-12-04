//! 使用 Vision 本地识别选区，再经文本翻译服务生成可定位的译文。

use super::provider::Provider;
use base64::Engine;
use objc2::AllocAnyThread;
use objc2::rc::Retained;
use objc2_app_kit::NSBitmapImageRep;
use objc2_core_foundation::CGRect;
use objc2_foundation::{NSArray, NSData, NSDictionary, NSString};
use objc2_vision::{VNImageRequestHandler, VNRecognizeTextRequest, VNRequestTextRecognitionLevel};

use super::translator::SnapTranslator;
use super::{
    BlockRect, TextTranslateRequest, TextTranslateResult, TranslateBlock, TranslateRequest,
    TranslateResult,
};

pub struct VisionTranslator {
    provider: Provider,
}

impl VisionTranslator {
    pub fn new() -> Result<Self, String> {
        Provider::new().map(|provider| Self { provider })
    }
}

impl SnapTranslator for VisionTranslator {
    fn translate(&self, request: &TranslateRequest) -> Result<TranslateResult, String> {
        let png = decode_png(&request.image_png_base64)?;
        let (width, height) = png_size(&png).ok_or("选区截图无法解码")?;
        let lines = recognize(
            &png,
            request.ocr_accurate,
            request.merge_lines,
            request.keep_line_breaks,
        )?;
        if lines.is_empty() {
            return Err("对不起，没有识别出任何文字".to_string());
        }
        let texts: Vec<_> = lines.iter().map(|line| line.text.as_str()).collect();
        let (source, target) =
            resolve_pair(&request.source_lang, &request.target_lang, &texts.join(" "));
        let translations = self.provider.translate_lines(&texts, &source, &target)?;
        let blocks = lines
            .into_iter()
            .zip(translations)
            .map(|(line, translated_text)| TranslateBlock {
                source_text: line.text,
                translated_text,
                source_rect: line.rect,
                translated_rect: None,
                text_color: None,
                background_color: None,
                line_height: None,
                line_count: Some(1),
                text_align: None,
                lang: None,
                skip_translate: false,
            })
            .collect();
        Ok(TranslateResult {
            source_lang: source,
            target_lang: target,
            image_width: width,
            image_height: height,
            translated_image: None,
            blocks,
        })
    }

    fn translate_text(
        &self,
        request: &TextTranslateRequest,
    ) -> Result<TextTranslateResult, String> {
        let text = request.text.trim();
        if text.is_empty() {
            return Err("没有可翻译的文字".to_string());
        }
        let (source, target) = resolve_pair(&request.source_lang, &request.target_lang, text);
        let compact;
        let lines: Vec<&str> = if request.merge_lines || !request.keep_line_breaks {
            compact = text.lines().collect::<Vec<_>>().join(" ");
            vec![compact.as_str()]
        } else {
            text.lines().collect()
        };
        let translated = self
            .provider
            .translate_lines(&lines, &source, &target)?
            .join("\n");
        Ok(TextTranslateResult {
            source_lang: source,
            target_lang: target,
            source_text: request.text.clone(),
            translated_text: translated,
        })
    }
}

#[link(name = "NaturalLanguage", kind = "framework")]
unsafe extern "C" {}

/// 自动模式使用 macOS 语言识别；返回实际语种供结果展示和朗读。
fn resolve_pair(from: &str, to: &str, text: &str) -> (String, String) {
    let source = if is_auto(from) {
        // SAFETY: +dominantLanguageForString: 接收 NSString，返回可空的 NSString。
        let language: Option<Retained<NSString>> = unsafe {
            objc2::msg_send![objc2::class!(NLLanguageRecognizer), dominantLanguageForString: &*NSString::from_str(text)]
        };
        language.map_or_else(|| "en".to_owned(), |value| value.to_string())
    } else {
        from.trim().to_owned()
    };
    let target = if is_auto(to) {
        if source.starts_with("zh") {
            "en"
        } else {
            "zh-CHS"
        }
    } else {
        to.trim()
    };
    let source = match source.as_str() {
        "zh-Hans" | "zh" => "zh-CHS".to_string(),
        "zh-Hant" => "zh-CHT".to_string(),
        _ => source,
    };
    (source, target.to_owned())
}

fn is_auto(code: &str) -> bool {
    let code = code.trim();
    code.is_empty() || code.eq_ignore_ascii_case("auto")
}

struct OcrLine {
    text: String,
    rect: BlockRect,
}

/// Vision OCR。坐标系：Vision 原点在左下，这里换成图片左上角的像素
fn recognize(
    png: &[u8],
    accurate: bool,
    merge_lines: bool,
    keep_line_breaks: bool,
) -> Result<Vec<OcrLine>, String> {
    let image = cgimage(png)?;
    let width = objc2_core_graphics::CGImage::width(Some(&image)) as f64;
    let height = objc2_core_graphics::CGImage::height(Some(&image)) as f64;
    let request = VNRecognizeTextRequest::new();
    request.setRecognitionLevel(if accurate {
        VNRequestTextRecognitionLevel::Accurate
    } else {
        VNRequestTextRecognitionLevel::Fast
    });
    request.setUsesLanguageCorrection(true);
    let languages = [
        "zh-Hans", "zh-Hant", "en-US", "ja-JP", "ko-KR", "fr-FR", "de-DE", "es-ES", "ru-RU",
    ]
    .map(NSString::from_str);
    let languages = NSArray::from_retained_slice(&languages);
    request.setRecognitionLanguages(&languages);
    request.setAutomaticallyDetectsLanguage(true);
    let options: Retained<NSDictionary<objc2_vision::VNImageOption, objc2::runtime::AnyObject>> =
        NSDictionary::new();
    let handler = unsafe {
        VNImageRequestHandler::initWithCGImage_options(
            VNImageRequestHandler::alloc(),
            &image,
            &options,
        )
    };
    handler
        .performRequests_error(&NSArray::from_slice(&[request.as_ref()]))
        .map_err(|error| format!("文字识别失败：{}", error.localizedDescription()))?;
    let mut lines = request
        .results()
        .map(|results| results.to_vec())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|observation| {
            let candidate = observation.topCandidates(1).iter().next()?;
            let text = candidate.string().to_string();
            if text.trim().is_empty() {
                return None;
            }
            let bounds = unsafe { observation.boundingBox() };
            Some(OcrLine {
                text,
                rect: vision_box(bounds, width, height),
            })
        })
        .collect::<Vec<_>>();
    // 行带和横坐标组成全序；不使用两点距离作比较，避免跨行时比较不传递。
    let row_height = (height * 0.02).max(1.0);
    lines.sort_by(|left, right| {
        (left.rect.y / row_height)
            .floor()
            .total_cmp(&(right.rect.y / row_height).floor())
            .then_with(|| left.rect.x.total_cmp(&right.rect.x))
            .then_with(|| left.rect.y.total_cmp(&right.rect.y))
    });
    if merge_lines && lines.len() > 1 {
        let text = lines
            .iter()
            .map(|line| line.text.as_str())
            .collect::<Vec<_>>()
            .join(if keep_line_breaks { "\n" } else { " " });
        let rect = union(lines.iter().map(|line| &line.rect));
        lines = vec![OcrLine { text, rect }];
    }
    Ok(lines)
}

/// Vision 的归一化框（原点左下）换成像素框（原点左上）
fn vision_box(bounds: CGRect, width: f64, height: f64) -> BlockRect {
    BlockRect {
        x: bounds.origin.x * width,
        y: (1.0 - bounds.origin.y - bounds.size.height) * height,
        width: bounds.size.width * width,
        height: bounds.size.height * height,
    }
}

fn union<'a>(rects: impl Iterator<Item = &'a BlockRect>) -> BlockRect {
    let mut acc: Option<BlockRect> = None;
    for rect in rects {
        acc = Some(match acc {
            None => rect.clone(),
            Some(current) => {
                let x = current.x.min(rect.x);
                let y = current.y.min(rect.y);
                BlockRect {
                    x,
                    y,
                    width: (current.x + current.width).max(rect.x + rect.width) - x,
                    height: (current.y + current.height).max(rect.y + rect.height) - y,
                }
            }
        });
    }
    acc.unwrap_or(BlockRect {
        x: 0.0,
        y: 0.0,
        width: 0.0,
        height: 0.0,
    })
}

fn cgimage(png: &[u8]) -> Result<Retained<objc2_core_graphics::CGImage>, String> {
    let data = NSData::from_vec(png.to_vec());
    let rep = NSBitmapImageRep::initWithData(NSBitmapImageRep::alloc(), &data)
        .ok_or("选区截图无法解码")?;
    rep.CGImage().ok_or_else(|| "选区截图无法解码".to_string())
}

fn decode_png(value: &str) -> Result<Vec<u8>, String> {
    base64::engine::general_purpose::STANDARD
        .decode(value.trim())
        .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(value.trim()))
        .map_err(|_| "选区截图无法解码".to_string())
}

fn png_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 24 || &bytes[0..8] != b"\x89PNG\r\n\x1a\n" {
        return None;
    }
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    (width > 0 && height > 0).then_some((width, height))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_source_language() {
        assert_eq!(
            resolve_pair("auto", "auto", "今天天气很好，我们去公园散步吧。"),
            ("zh-CHS".into(), "en".into())
        );
        assert_eq!(
            resolve_pair("auto", "auto", "Good morning, it is a beautiful day."),
            ("en".into(), "zh-CHS".into())
        );
        assert_eq!(
            resolve_pair("auto", "auto", "今日はとても良い天気です。"),
            ("ja".into(), "zh-CHS".into())
        );
    }

    fn image_request() -> TranslateRequest {
        TranslateRequest {
            image_png_base64: base64::engine::general_purpose::STANDARD
                .encode(include_bytes!("../../../tests/fixtures/ocr-sample.png")),
            source_lang: "auto".into(),
            target_lang: "auto".into(),
            ocr_accurate: true,
            merge_lines: false,
            keep_line_breaks: true,
        }
    }

    #[test]
    fn recognizes_fixture_png_locally() -> Result<(), String> {
        let png = decode_png(&image_request().image_png_base64)?;
        let lines = recognize(&png, true, false, true)?;
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].text, "Good morning, today is a wonderful day.");
        assert!(lines[0].rect.width > 0.0);
        Ok(())
    }

    #[test]
    #[ignore = "通过公开在线翻译服务发送合成样例，需网络"]
    fn translates_fixture_png_online() -> Result<(), String> {
        let result = VisionTranslator::new()?.translate(&image_request())?;
        assert_eq!(result.source_lang, "en");
        assert_eq!(result.target_lang, "zh-CHS");
        assert_eq!(result.blocks.len(), 1);
        assert!(result.blocks[0].translated_text.contains("早上好"));
        println!(
            "{} → {}",
            result.blocks[0].source_text, result.blocks[0].translated_text
        );
        Ok(())
    }

    #[test]
    fn vision_box_flips_origin() {
        let bounds = CGRect {
            origin: objc2_core_foundation::CGPoint { x: 0.1, y: 0.2 },
            size: objc2_core_foundation::CGSize {
                width: 0.3,
                height: 0.4,
            },
        };
        let rect = vision_box(bounds, 100.0, 200.0);
        assert!((rect.x - 10.0).abs() < 0.01);
        assert!((rect.y - 80.0).abs() < 0.01);
        assert!((rect.width - 30.0).abs() < 0.01);
        assert!((rect.height - 80.0).abs() < 0.01);
    }
}
