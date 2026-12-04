//! 调用翻译实现并校验结果（规格 §7.2、§7.5 snaptrans_translate）；
//! 翻译剪贴板与显示上次结果（settings 规格 §6.9 P2、P3，§7）

use base64::Engine;
use tauri::AppHandle;

use super::state::{LastResult, lock, snap_state};
use super::{
    BlockRect, TextTranslateRequest, TextTranslateResult, TranslateRequest, TranslateResult,
};
use crate::applog::log_line;
use crate::settings::{self, SnaptransSettings};

/// 调 SnapTranslator::translate，再校验结果
///
/// 注：调用方负责放到 spawn_blocking；占位实现返回「翻译接口未实现」。
/// ocrAccurate / mergeLines / keepLineBreaks 从设置填，覆盖前端传的值（settings 规格 §6.9 P1）。
/// 成功后记为上次结果（P3），并按设置播提示音、朗读译文（§6.4、§6.5）
pub fn translate(app: &AppHandle, request: &TranslateRequest) -> Result<TranslateResult, String> {
    let settings = settings::snaptrans_settings(app)?;
    let request = with_settings(request, &settings);
    let translator = snap_state(app)?.translator.clone();
    let result = validate(translator.translate(&request)?)?;
    remember(app, LastResult::Image);
    let text = result
        .blocks
        .iter()
        .map(|block| block.translated_text.trim())
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    settings::on_translated(app, &text, &result.target_lang);
    Ok(result)
}

/// 用设置填 P1 三个字段；mergeLines 为 true 时 keepLineBreaks 强制 false（§2.3）
pub(crate) fn with_settings(
    request: &TranslateRequest,
    settings: &SnaptransSettings,
) -> TranslateRequest {
    TranslateRequest {
        ocr_accurate: settings.ocr_accurate,
        merge_lines: settings.merge_lines,
        keep_line_breaks: settings.effective_keep_line_breaks(),
        ..request.clone()
    }
}

/// 记下最近一次成功的结果；锁异常只记日志
fn remember(app: &AppHandle, result: LastResult) {
    match snap_state(app)
        .and_then(|state| lock(&state.last_result).map(|mut last| *last = Some(result)))
    {
        Ok(()) => {}
        Err(error) => log_line!("[snaptrans] 记录上次结果失败：{error}"),
    }
}

/// 剪贴板里没有文字时的文案（settings 规格 §7【提案】）
const NO_CLIPBOARD_TEXT: &str = "剪贴板里没有文字";

/// 翻译剪贴板里的文字（P2）：读剪贴板 → 用设置组 TextTranslateRequest → SnapTranslator::translate_text
///
/// 注：在后台线程调用；占位实现返回「翻译接口未实现」
pub(crate) fn translate_clipboard(app: &AppHandle) -> Result<TextTranslateResult, String> {
    let text = super::clipboard::read_text(app)?
        .filter(|text| !text.trim().is_empty())
        .ok_or_else(|| NO_CLIPBOARD_TEXT.to_string())?;
    let settings = settings::snaptrans_settings(app)?;
    let request = text_request(text, &settings);
    let translator = snap_state(app)?.translator.clone();
    let result = translator.translate_text(&request)?;
    remember(app, LastResult::Text(result.clone()));
    settings::on_translated(app, &result.translated_text, &result.target_lang);
    Ok(result)
}

pub(crate) fn text_request(text: String, settings: &SnaptransSettings) -> TextTranslateRequest {
    TextTranslateRequest {
        text,
        source_lang: settings.from_lang.clone(),
        target_lang: settings.to_lang.clone(),
        merge_lines: settings.merge_lines,
        keep_line_breaks: settings.effective_keep_line_breaks(),
    }
}

/// 托盘「翻译剪贴板」和对应快捷键：照实提示结果或错误（§7：不许点了没反应）
///
/// 注：在后台线程调用；结果或错误交给主窗口的应用内弹窗，不写持久日志
pub(crate) fn translate_clipboard_from_ui(app: &AppHandle) {
    let message = match translate_clipboard(app) {
        Ok(result) => result.translated_text,
        Err(error) => error,
    };
    settings::show_notice(app, message);
}

/// 托盘「显示/隐藏结果」和对应快捷键（P3），两处走这同一条路
///
/// 注：在后台线程调用。不新造结果窗，作用在已有的钉图窗口上（pin::toggle_pins）。
/// 官方「显示/隐藏结果窗口」到底作用在哪个窗口还在等产品调研查，当前作用在钉图是
/// 总架构的临时裁定（2026-10-17 19:34）。
/// 一个钉图都没有时：上次是文字翻译就在主窗口显示译文，
/// 其他情况一律提示「还没有翻译结果」
pub(crate) fn toggle_result_from_ui(app: &AppHandle) {
    match super::pin::toggle_pins(app) {
        Ok(super::pin::PinToggle::NoPins) => {}
        Ok(_) => return,
        Err(error) => {
            settings::show_notice(app, error);
            return;
        }
    }
    let last = snap_state(app).and_then(|state| lock(&state.last_result).map(|last| last.clone()));
    let message = match last {
        Err(error) => error,
        Ok(Some(LastResult::Text(result))) => result.translated_text,
        Ok(Some(LastResult::Image) | None) => "还没有翻译结果".to_string(),
    };
    settings::show_notice(app, message);
}

/// 校验：图片宽高 > 0；译图 Base64 能解码；块坐标不在图片范围内的块丢掉（【提案】）
///
/// 注：块坐标同时检查 sourceRect 和非空的 translatedRect
pub(crate) fn validate(mut result: TranslateResult) -> Result<TranslateResult, String> {
    if result.image_width == 0 || result.image_height == 0 {
        return Err("翻译结果的图片尺寸无效".to_string());
    }
    if let Some(image) = &result.translated_image {
        base64::engine::general_purpose::STANDARD
            .decode(image.base64.trim())
            .map_err(|_| "翻译结果的译图无法解码".to_string())?;
    }
    let width = f64::from(result.image_width);
    let height = f64::from(result.image_height);
    result.blocks.retain(|block| {
        inside(&block.source_rect, width, height)
            && block
                .translated_rect
                .as_ref()
                .is_none_or(|rect| inside(rect, width, height))
    });
    Ok(result)
}

fn inside(rect: &BlockRect, width: f64, height: f64) -> bool {
    let values = [rect.x, rect.y, rect.width, rect.height];
    values.iter().all(|value| value.is_finite())
        && rect.x >= 0.0
        && rect.y >= 0.0
        && rect.width >= 0.0
        && rect.height >= 0.0
        && rect.x + rect.width <= width
        && rect.y + rect.height <= height
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snaptrans::translator::{SnapTranslator, UnimplementedTranslator};
    use crate::snaptrans::{EncodedImage, TranslateBlock};

    fn block(x: f64, translated: Option<BlockRect>) -> TranslateBlock {
        TranslateBlock {
            source_text: "原文".to_string(),
            translated_text: "译文".to_string(),
            source_rect: BlockRect {
                x,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            },
            translated_rect: translated,
            text_color: None,
            background_color: None,
            line_height: None,
            line_count: None,
            text_align: None,
            lang: None,
            skip_translate: false,
        }
    }

    fn result(blocks: Vec<TranslateBlock>, image: Option<EncodedImage>) -> TranslateResult {
        TranslateResult {
            source_lang: "auto".to_string(),
            target_lang: "auto".to_string(),
            image_width: 100,
            image_height: 50,
            translated_image: image,
            blocks,
        }
    }

    #[test]
    fn placeholder_returns_fixed_error() {
        let request = TranslateRequest {
            image_png_base64: String::new(),
            source_lang: "auto".to_string(),
            target_lang: "auto".to_string(),
            ocr_accurate: false,
            merge_lines: false,
            keep_line_breaks: false,
        };
        let outcome = UnimplementedTranslator.translate(&request);
        assert_eq!(outcome.err(), Some("翻译接口未实现".to_string()));
        let text = text_request("hello".to_string(), &SnaptransSettings::default());
        let outcome = UnimplementedTranslator.translate_text(&text);
        assert_eq!(outcome.err(), Some("翻译接口未实现".to_string()));
    }

    /// P1：三个字段从设置填，前端传的被覆盖；mergeLines 开时 keepLineBreaks 强制 false
    #[test]
    fn request_takes_settings() -> Result<(), String> {
        let from_front: TranslateRequest = serde_json::from_str(
            r#"{"imagePngBase64":"AA==","sourceLang":"en","targetLang":"zh-CHS"}"#,
        )
        .map_err(|e| e.to_string())?;
        assert!(
            !from_front.ocr_accurate && !from_front.merge_lines && !from_front.keep_line_breaks
        );
        let settings = SnaptransSettings {
            ocr_accurate: true,
            merge_lines: true,
            keep_line_breaks: true,
            ..SnaptransSettings::default()
        };
        let filled = with_settings(&from_front, &settings);
        assert!(filled.ocr_accurate);
        assert!(filled.merge_lines);
        assert!(!filled.keep_line_breaks);
        assert_eq!(filled.source_lang, "en");
        assert_eq!(filled.image_png_base64, "AA==");
        let text = text_request("a\nb".to_string(), &settings);
        assert_eq!(text.source_lang, "auto");
        assert!(text.merge_lines && !text.keep_line_breaks);
        let value = serde_json::to_value(&filled).map_err(|e| e.to_string())?;
        assert_eq!(value.get("keepLineBreaks"), Some(&serde_json::json!(false)));
        assert_eq!(value.get("ocrAccurate"), Some(&serde_json::json!(true)));
        Ok(())
    }

    #[test]
    fn drops_blocks_outside_image() {
        let outside = BlockRect {
            x: 95.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        };
        let input = result(
            vec![
                block(0.0, None),
                block(95.0, None),
                block(0.0, Some(outside)),
            ],
            None,
        );
        let kept = validate(input).map(|value| value.blocks.len());
        assert_eq!(kept, Ok(1));
    }

    #[test]
    fn rejects_zero_size_and_bad_image() {
        let mut zero = result(Vec::new(), None);
        zero.image_width = 0;
        assert!(validate(zero).is_err());
        let bad = result(
            Vec::new(),
            Some(EncodedImage {
                mime: "image/png".to_string(),
                base64: "不是 base64".to_string(),
            }),
        );
        assert!(validate(bad).is_err());
    }
}
